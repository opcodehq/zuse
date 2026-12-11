use super::*;
#[test]
fn positive_create_authority_requires_every_exact_server_owned_receipt_binding() {
    let request: Request = serde_json::from_value(json!({"version":1,"provider":"boat","purpose":"initial-allocation","operationId":"operation-positive","workspaceId":"workspace-positive","generation":3,"storageIncarnationId":"storage-positive","sourceMachineId":"bx_positive","imagePins":{"runtimeSha256":"a".repeat(64),"supervisorSha256":"b".repeat(64),"serviceSha256":"c".repeat(64),"manifestSha256":"d".repeat(64),"helperSha256":"e".repeat(64)}})).unwrap();
    assert!(request.valid());
    let row = json!({"request_config":{"rustPositiveCreateReceipt":positive_create_source(&request,"snapshot-positive","name-positive")}});
    let authority =
        verified_create_source(&row, &request, "snapshot-positive", "name-positive").unwrap();
    assert!(authority.matches_request(&request, "snapshot-positive", "name-positive"));
    assert!(crate::providers::boat::receipt_names_source(
        &authority,
        "bx_positive",
        "snapshot-positive",
        "name-positive"
    ));
    for key in [
        "provider",
        "operationId",
        "workspaceId",
        "generation",
        "sourceArtifactId",
        "machineName",
        "machineId",
        "storageIncarnationId",
        "imagePins",
    ] {
        let mut forged = row.clone();
        forged["request_config"]["rustPositiveCreateReceipt"][key] = json!("forged");
        assert!(
            verified_create_source(&forged, &request, "snapshot-positive", "name-positive")
                .is_none(),
            "{key}"
        );
    }
    assert!(
        verified_create_source(&json!({}), &request, "snapshot-positive", "name-positive")
            .is_none()
    );
    assert!(!crate::providers::boat::receipt_names_source(
        &authority,
        "unrelated-machine",
        "snapshot-positive",
        "name-positive"
    ));
    let mut stale = request.clone();
    stale.generation += 1;
    assert!(!authority.matches_request(&stale, "snapshot-positive", "name-positive"));
}
