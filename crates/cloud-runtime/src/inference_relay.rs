//! Loopback HTTP adapter for the hosted engine's existing streaming transport.
//! This listener conveys no authority: the API authenticates the runtime socket.
use anyhow::Result;
use axum::{
    Router,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::any,
};
use zuse_protocol::cloud_gateway::{INFERENCE_LIMIT, InferenceRequest};

pub async fn start(
    computer: String,
    cancel: tokio_util::sync::CancellationToken,
) -> Result<String> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let router = Router::new()
        .route("/v1/inference/{operation}", any(forward))
        .with_state(computer)
        .layer(axum::extract::DefaultBodyLimit::max(INFERENCE_LIMIT));
    tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(cancel.cancelled_owned())
            .await;
    });
    Ok(origin)
}
async fn forward(
    State(computer): State<String>,
    Path(operation): Path<String>,
    headers: HeaderMap,
    bytes: axum::body::Bytes,
) -> axum::response::Response {
    let request = InferenceRequest {
        id: uuid::Uuid::new_v4().to_string(),
        token: headers
            .get("authorization")
            .and_then(|h| h.to_str().ok())
            .and_then(|h| h.strip_prefix("Bearer "))
            .unwrap_or("")
            .into(),
        operation,
        headers: ["x-zuse-request-id", "x-zuse-chat-id"]
            .into_iter()
            .filter_map(|name| {
                headers
                    .get(name)
                    .and_then(|h| h.to_str().ok())
                    .map(|v| (name.into(), v.into()))
            })
            .collect(),
        body: if bytes.is_empty() {
            serde_json::Value::Null
        } else {
            match serde_json::from_slice(&bytes) {
                Ok(value) => value,
                Err(_) => return StatusCode::BAD_REQUEST.into_response(),
            }
        },
    };
    let Ok(mut replies) = zuse_rpc::cloud_inference::request(&computer, request).await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Ok(Some(first)) =
        tokio::time::timeout(std::time::Duration::from_secs(30), replies.recv()).await
    else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let status = first
        .status
        .and_then(|s| StatusCode::from_u16(s).ok())
        .unwrap_or(StatusCode::BAD_GATEWAY);
    let stream = futures::stream::unfold((replies, first.done), |(mut replies, done)| async move {
        if done {
            return None;
        }
        match tokio::time::timeout(std::time::Duration::from_secs(130), replies.recv()).await {
            Ok(Some(reply)) if reply.done => None,
            Ok(Some(reply)) => Some((Ok::<_, std::io::Error>(reply.data), (replies, false))),
            _ => Some((
                Err(std::io::Error::other("inference_relay_disconnected")),
                (replies, true),
            )),
        }
    });
    (
        status,
        [(
            "content-type",
            if status.is_success() {
                "text/event-stream"
            } else {
                "application/json"
            },
        )],
        Body::from_stream(stream),
    )
        .into_response()
}
