//! Request bodies have a total read deadline. A client that opens a request and
//! drips bytes cannot keep a handler, buffer, or admission permit indefinitely.
use super::*;
use futures::StreamExt;
use std::{sync::Arc, time::Duration};
use tokio::sync::Semaphore;

/// Generous for the largest JSON and chunked-upload bodies on the main listener.
pub(super) const BODY_DEADLINE: Duration = Duration::from_secs(30);
/// GitHub delivers from its own network; a full 25 MB payload arrives well inside this.
pub(super) const WEBHOOK_BODY_DEADLINE: Duration = Duration::from_secs(20);
/// Concurrent webhook deliveries buffered at once (memory bound: permits x 25 MB).
pub(crate) const WEBHOOK_PERMITS: usize = 4;
/// A busy receiver waits briefly for a slot instead of queueing without bound.
pub(super) const WEBHOOK_ADMISSION_WAIT: Duration = Duration::from_secs(2);

/// Wraps the request body so that reading fails once `limit` has elapsed since
/// the request reached the handler stack. Bodiless methods are left untouched,
/// which keeps WebSocket upgrades and long-lived response streams unaffected.
pub(super) fn with_body_deadline(
    request: axum::extract::Request,
    limit: Duration,
) -> axum::extract::Request {
    if matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    ) {
        return request;
    }
    let deadline = tokio::time::Instant::now() + limit;
    let (parts, body) = request.into_parts();
    let stream = futures::stream::unfold(Some(body.into_data_stream()), move |state| async move {
        let mut stream = state?;
        match tokio::time::timeout_at(deadline, stream.next()).await {
            Ok(Some(Ok(bytes))) => Some((Ok(bytes), Some(stream))),
            Ok(Some(Err(error))) => Some((Err(std::io::Error::other(error)), None)),
            Ok(None) => None,
            Err(_) => Some((
                Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "request body deadline exceeded",
                )),
                None,
            )),
        }
    });
    axum::extract::Request::from_parts(parts, axum::body::Body::from_stream(stream))
}

pub(super) async fn body_deadline(
    request: axum::extract::Request,
    next: middleware::Next,
) -> Response {
    next.run(with_body_deadline(request, BODY_DEADLINE)).await
}

pub(super) fn webhook_gate() -> Arc<Semaphore> {
    Arc::new(Semaphore::new(WEBHOOK_PERMITS))
}

pub(super) async fn github_webhook_admission(
    State(gate): State<Arc<Semaphore>>,
    request: axum::extract::Request,
    next: middleware::Next,
) -> Response {
    // Bound buffered memory with a small permit pool, but never let one slow
    // sender hold a permit past the body deadline or block others indefinitely.
    let Ok(Ok(_permit)) = tokio::time::timeout(WEBHOOK_ADMISSION_WAIT, gate.acquire_owned()).await
    else {
        return ApiError::new(StatusCode::TOO_MANY_REQUESTS, "github_webhook_busy").into_response();
    };
    next.run(with_body_deadline(request, WEBHOOK_BODY_DEADLINE))
        .await
}
