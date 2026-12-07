use super::{ProviderError, boat::Boat, contract::*};
use axum::{Json, Router, routing::get};
use serde_json::json;

#[tokio::test]
async fn incomplete_reconciliation_listing_is_not_treated_as_absence() {
    let app = Router::new().route(
        "/sandboxes",
        get(|| async { Json(json!({"sandboxes":[],"pageInfo":{"nextCursor":"repeated-cursor"}})) }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio_util::task::AbortOnDropHandle::new(tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    }));
    let mut provider = Boat::new("test-private-key".into()).unwrap();
    provider.rest.test_endpoint(endpoint);
    assert_eq!(
        provider.find_allocation("task-one").await.unwrap_err(),
        ProviderError::InvalidResponse
    );
    drop(server);
}

#[path = "boat_tests/failure_observations.rs"]
mod failure_observations;
