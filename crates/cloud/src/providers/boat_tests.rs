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

/// A Boat endpoint serving one ready saved snapshot and one running sandbox
/// created with `labels`.
async fn source_endpoint(
    labels: serde_json::Value,
) -> (Boat, tokio_util::task::AbortOnDropHandle<()>) {
    let app = Router::new()
        .route(
            "/saved-snapshots/snap-one",
            get(|| async { Json(json!({"snapshot":{"name":"snap-one","status":"ready"}})) }),
        )
        .route(
            "/sandboxes/bx_one",
            get(move || {
                let labels = labels.clone();
                async move {
                    Json(
                        json!({"sandbox":{"id":"bx_one","name":"name-one","state":"running",
                        "hydrated":false,"labels":labels}}),
                    )
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio_util::task::AbortOnDropHandle::new(tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    }));
    let mut provider = Boat::new("test-private-key".into()).unwrap();
    provider.rest.test_endpoint(endpoint);
    (provider, server)
}

fn create_request(
    edit: impl FnOnce(&mut serde_json::Value),
) -> crate::managed_bases::bootstrap::Request {
    let mut value = json!({"version":1,"provider":"boat","purpose":"initial-allocation",
        "operationId":"op-one","workspaceId":"workspace-one","generation":1,
        "storageIncarnationId":"disk-one","sourceMachineId":"bx_one",
        "imagePins":{"runtimeSha256":"a".repeat(64),"supervisorSha256":"b".repeat(64),
        "serviceSha256":"c".repeat(64),"manifestSha256":"d".repeat(64),"helperSha256":"e".repeat(64)}});
    edit(&mut value);
    let request: crate::managed_bases::bootstrap::Request = serde_json::from_value(value).unwrap();
    assert!(request.valid());
    request
}

#[tokio::test]
async fn initial_source_receipt_only_excuses_missing_labels_for_this_exact_boat_source() {
    let receipt = |edit: fn(&mut serde_json::Value), artifact: &str, name: &str| {
        VerifiedCreateSource::from_fenced_positive_create(&create_request(edit), artifact, name)
    };
    let matching = receipt(|_| {}, "snap-one", "name-one");
    let verify = |labels: serde_json::Value, receipt: Option<VerifiedCreateSource>| async move {
        let (provider, _server) = source_endpoint(labels).await;
        provider
            .verify_initial_source("bx_one", "snap-one", "name-one", receipt.as_ref())
            .await
    };
    let full = json!({"zuse-source-artifact":"snap-one","zuse-allocation-name":"name-one"});

    // No receipt: the strict path needs both create labels.
    assert_eq!(verify(full.clone(), None).await, Ok(()));
    assert_eq!(verify(json!({}), None).await, Err(ProviderError::Rejected));
    assert_eq!(
        verify(json!({"zuse-source-artifact":"snap-one"}), None).await,
        Err(ProviderError::Rejected)
    );

    // A receipt for this exact source excuses missing labels...
    assert_eq!(verify(json!({}), Some(matching)).await, Ok(()));
    let matching = || receipt(|_| {}, "snap-one", "name-one");
    assert_eq!(
        verify(
            json!({"zuse-allocation-operation":"op-one"}),
            Some(matching())
        )
        .await,
        Ok(())
    );
    // ...but never a label that names something else.
    assert_eq!(
        verify(
            json!({"zuse-source-artifact":"snap-other","zuse-allocation-name":"name-one"}),
            Some(matching())
        )
        .await,
        Err(ProviderError::Rejected)
    );
    // A receipt minted under another operation is refused by the label.
    let mut wrong_operation = full.clone();
    wrong_operation["zuse-allocation-operation"] = json!("op-other");
    assert_eq!(
        verify(wrong_operation, Some(matching())).await,
        Err(ProviderError::Rejected)
    );

    // A receipt for another Boat source is no authority here.
    for other in [
        receipt(
            |v| v["sourceMachineId"] = json!("bx_other"),
            "snap-one",
            "name-one",
        ),
        receipt(|_| {}, "snap-other", "name-one"),
        receipt(|_| {}, "snap-one", "name-other"),
        receipt(|v| v["provider"] = json!("boxd"), "snap-one", "name-one"),
    ] {
        assert_eq!(
            verify(json!({}), Some(other)).await,
            Err(ProviderError::Rejected)
        );
    }
}

#[path = "boat_tests/failure_observations.rs"]
mod failure_observations;
