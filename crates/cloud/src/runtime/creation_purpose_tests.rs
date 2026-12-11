//! A Zapper's computer is created like any other: the purpose marks it, and
//! sizes follow the same plan rules.
use super::*;

fn body(purpose: Option<&str>, size: Option<&str>) -> CreateWorkspace {
    serde_json::from_value(json!({
        "projectId": "project",
        "providerId": "boxd",
        "baseRef": "main",
        "agent": "claude",
        "model": "fixture",
        "idempotencyKey": "key",
        "purpose": purpose,
        "sizeId": size,
    }))
    .unwrap()
}

#[test]
fn zapper_is_a_known_purpose_with_no_size_of_its_own() {
    assert!(validate(&body(Some("zapper"), None)).is_ok());
    assert!(validate(&body(Some("zapper"), Some("default"))).is_ok());
    assert_eq!(
        validate(&body(Some("helper"), None)).unwrap_err().code,
        "invalid_cloud_workspace_purpose"
    );
}
