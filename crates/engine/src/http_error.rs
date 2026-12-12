//! Keep transport causes when HTTP errors cross string-based RPC/sync seams.

use std::error::Error;

/// reqwest's Display omits its source chain, including DNS/TLS/socket errors.
/// Retain that chain and the destination origin, excluding URL credentials,
/// paths and queries that may contain tokens or other private values.
pub(crate) fn describe_http_error(error: reqwest::Error) -> String {
    zuse_sync::budget::shared().observe_error(&error);
    let origin = error.url().map(|url| url.origin().ascii_serialization());
    let error = error.without_url();
    let mut message = match origin {
        Some(origin) => format!("{origin}: {error}"),
        None => error.to_string(),
    };
    let mut source = error.source();
    while let Some(cause) = source {
        message.push_str(": ");
        message.push_str(&cause.to_string());
        source = cause.source();
    }
    message
}
