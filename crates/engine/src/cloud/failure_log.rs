//! Cloud failures are logged where they happen, with the real cause.
//!
//! Every non-success answer and every transport failure of a cloud request is
//! logged here with its method, path, HTTP status and the server's error code.
//! Request bodies, query strings, tokens and headers are never logged. A loop
//! that fails the same way every second logs the first failure and then one
//! line a minute with the number of repeats it held back.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long the same failure stays quiet after it was logged.
const QUIET: Duration = Duration::from_secs(60);
/// Distinct failures remembered at once; past this the memory starts over.
const MAX_KEYS: usize = 512;

#[derive(Default)]
pub(crate) struct Throttle {
    seen: Mutex<HashMap<String, (Instant, u64)>>,
}

impl Throttle {
    /// `Some(repeats held back since the last line)` when `key` should be
    /// logged now, `None` while it is quiet.
    pub(crate) fn admit(&self, key: &str) -> Option<u64> {
        self.admit_at(key, Instant::now())
    }

    fn admit_at(&self, key: &str, now: Instant) -> Option<u64> {
        let mut seen = self
            .seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((at, held)) = seen.get_mut(key) {
            if now.duration_since(*at) < QUIET {
                *held += 1;
                return None;
            }
            let repeats = *held;
            *at = now;
            *held = 0;
            return Some(repeats);
        }
        if seen.len() >= MAX_KEYS {
            seen.clear();
        }
        seen.insert(key.to_owned(), (now, 0));
        Some(0)
    }
}

fn throttle() -> &'static Throttle {
    static THROTTLE: std::sync::OnceLock<Throttle> = std::sync::OnceLock::new();
    THROTTLE.get_or_init(Throttle::default)
}

/// Whether a repeating failure named `key` should be logged now; see [`Throttle`].
pub(crate) fn admit(key: &str) -> Option<u64> {
    throttle().admit(key)
}

/// An error with every cause in its chain, `outer: inner: root`.
pub(crate) fn chain(error: &(dyn std::error::Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        if !text.ends_with(&cause_text) {
            text.push_str(": ");
            text.push_str(&cause_text);
        }
        source = cause.source();
    }
    text
}

/// The stable reason a failed cloud call carries to the user: `http <status>
/// <code>` for an answer from the service, otherwise the real error text.
pub(crate) fn reason(error: &anyhow::Error) -> String {
    if let Some(failure) = error.downcast_ref::<super::CloudHttpFailure>() {
        return failure.reason();
    }
    if let Some(rpc) = error.downcast_ref::<zuse_rpc::RpcError>() {
        return match rpc {
            zuse_rpc::RpcError::Capability(code) => code.clone(),
            other => other.to_string(),
        };
    }
    format!("{error:#}")
}

/// A cloud service answered `status` (with `code` from its body, if any).
pub(crate) fn http_failure(verb: &reqwest::Method, path: &[&str], status: u16, code: Option<&str>) {
    let route = path.join("/");
    let key = format!("{verb} {route} {status} {}", code.unwrap_or("-"));
    let Some(repeats) = throttle().admit(&key) else {
        return;
    };
    let code = code.unwrap_or("-");
    if status >= 500 {
        tracing::warn!(method = %verb, route, status, code, repeats, "cloud request failed");
    } else {
        tracing::warn!(method = %verb, route, status, code, repeats, "cloud request refused");
    }
}

/// A cloud request did not get an answer at all (connect, TLS, timeout, a
/// dropped body). `error` must not carry the URL (see `reqwest::Error::without_url`).
pub(crate) fn transport_failure(
    verb: &reqwest::Method,
    path: &[&str],
    stage: &'static str,
    error: &(dyn std::error::Error + 'static),
) {
    let route = path.join("/");
    let key = format!("{verb} {route} transport {stage}");
    let Some(repeats) = throttle().admit(&key) else {
        return;
    };
    tracing::warn!(method = %verb, route, stage, repeats, error = %chain(error), "cloud request unreachable");
}

/// The call belonged to an account or workspace that is no longer open. Its
/// caller is gone with it: a normal end of every switch, not a failure.
fn superseded(error: &anyhow::Error) -> bool {
    reason(error).starts_with("Your account changed")
}

/// A cloud RPC the app called failed; logs `method` with the full cause and
/// returns the RPC error the app sees (unchanged).
pub(crate) fn rpc_failure(method: &str, error: anyhow::Error) -> zuse_rpc::RpcError {
    if superseded(&error) {
        tracing::debug!(method, "cloud rpc ended with its workspace");
        return super::rpc_error(error);
    }
    let key = format!("rpc {method} {}", reason(&error));
    if let Some(repeats) = throttle().admit(&key) {
        tracing::warn!(method, repeats, reason = %reason(&error), error = %format!("{error:#}"), "cloud rpc failed");
    }
    super::rpc_error(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_from_the_workspace_before_a_switch_is_not_a_failure() {
        assert!(superseded(&anyhow::anyhow!(
            "Your account changed. Reopen this view."
        )));
        assert!(!superseded(&anyhow::anyhow!("The computer is offline.")));
    }

    #[test]
    fn the_same_failure_logs_once_a_minute_with_its_repeats() {
        let throttle = Throttle::default();
        let start = Instant::now();
        assert_eq!(throttle.admit_at("a", start), Some(0));
        assert_eq!(throttle.admit_at("a", start + Duration::from_secs(1)), None);
        assert_eq!(throttle.admit_at("a", start + Duration::from_secs(2)), None);
        assert_eq!(
            throttle.admit_at("b", start + Duration::from_secs(2)),
            Some(0)
        );
        assert_eq!(
            throttle.admit_at("a", start + QUIET + Duration::from_secs(1)),
            Some(2)
        );
    }

    #[test]
    fn the_reason_names_the_status_and_code_or_the_real_error() {
        let failure: anyhow::Error = super::super::CloudHttpFailure::from_body(
            reqwest::StatusCode::SERVICE_UNAVAILABLE,
            br#"{"error":"workspace_gateway_reconnecting"}"#,
        )
        .into();
        assert_eq!(reason(&failure), "http 503 workspace_gateway_reconnecting");
        let bare: anyhow::Error =
            super::super::CloudHttpFailure::from_body(reqwest::StatusCode::BAD_GATEWAY, b"").into();
        assert_eq!(reason(&bare), "http 502");
        let other = anyhow::anyhow!("disk full").context("could not save the queue");
        assert_eq!(reason(&other), "could not save the queue: disk full");
    }
}
