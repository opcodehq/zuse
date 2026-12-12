//! Diagnostics ingress proves a live Core without pretending project preparation
//! or the selected coding agent is ready. Only a current failed stage can repair.
use super::*;
pub(super) fn failed_preparation_ingress(row: &Value) -> bool {
    let config = &row["request_config"];
    let ingress = &config["rustPreparationIngress"];
    let Some(operation) = config["rustAllocationOperationId"]
        .as_str()
        .filter(|v| uuid::Uuid::parse_str(v).is_ok())
    else {
        return false;
    };
    let Some(connected) = ingress["connectedAt"].as_i64().filter(|v| *v > 0) else {
        return false;
    };
    // A fast start brings the runtime online (its early agent ready) before
    // the checkout finishes; a checkout that then fails leaves it online but
    // still in setup. That computer needs the same repair, or Retry has
    // nothing to run (the 2026-12-02 stuck chat).
    let early_agent_online = row["runtime_state"] == "online"
        && config["rustFastStartVersion"] == 1
        && config["rustAgentPreparationReady"] == true;
    row["state"] == "setup"
        && row["desired_state"] == "ready"
        && (row["runtime_state"] == "connecting" || early_agent_online)
        && config["runtimeRpcProtocol"] == zuse_protocol::cloud_gateway::RUST_RPC
        && config["rustPreparationVersion"] == 1
        && storage_enrolled(row)
        && ingress["version"] == 1
        && ingress["operationId"] == operation
        && ingress["generation"] == config["runtimeGeneration"]
        && ingress["sourceMachineId"] == row["provider_sandbox_id"]
        && row["provider_sandbox_id"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
        && ingress["storageIncarnationId"] == config["rustRuntimeStorage"]["storageIncarnationId"]
        && [
            ("repository", "repository_preparation_failed"),
            (
                "repository",
                zuse_protocol::cloud_computers::REPOSITORY_NETWORK_UNAVAILABLE,
            ),
            ("environment", "environment_setup_failed"),
            ("credentials", "credential_preparation_failed"),
        ]
        .iter()
        .any(|(stage, code)| {
            let failed = &config["preparation"][*stage];
            row["status_code"] == *code
                && failed["state"] == "failed"
                && failed["operationId"] == operation
                && failed["errorCode"] == *code
                && failed["updatedAt"]
                    .as_i64()
                    .is_some_and(|at| at >= connected)
        })
}
