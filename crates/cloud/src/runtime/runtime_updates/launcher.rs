//! Upgrade the equality-only gate on already-running managed root machines.
//! A successful exec is evidence about this installation, never the whole base.
use super::*;
use crate::providers::{MachineState, registry::Registry};
use std::time::Duration;

const GATE: &str = include_str!("../../../../../infra/cloud/harness-release.py");
const HELPER: &str = include_str!("../../../../../infra/cloud/runtime-update.py");
const INSTALL: &str = include_str!("../../../../../infra/cloud/runtime-gate-install.py");

fn command() -> String {
    let source = GATE
        .split_once("# BEGIN verified-runtime-gate-v1")
        .unwrap()
        .1
        .split_once("# END verified-runtime-gate-v1")
        .unwrap()
        .0
        .trim();
    let script = format!(
        "GATE_SOURCE = {}\nHELPER_SOURCE = {}\n{INSTALL}",
        json!(source),
        json!(HELPER)
    );
    format!(
        "sudo -n /usr/bin/python3 -I -B -c '{}'",
        script.replace('\'', "'\\''")
    )
}

const MAX_INSTALL_ATTEMPTS: u64 = 5;
fn failure_metadata(row: &Value, now: i64, unsupported: bool) -> Value {
    let attempts = row["request_config"]["rustRuntimeGateAttempts"]
        .as_u64()
        .unwrap_or(0)
        .saturating_add(1);
    let terminal = unsupported || attempts >= MAX_INSTALL_ATTEMPTS;
    json!({"rustRuntimeGateAttempts":attempts,"rustRuntimeGateInstallerVersion":2,
        "rustRuntimeGateBootVerified":false,"rustRuntimeGateNeedsRecreation":terminal,
        "rustRuntimeGateStatus":if unsupported {"unsupported"} else if terminal {"needs-recreation"} else {"deferred"},
        "rustRuntimeGateError":if unsupported {"launcher_layout_unsupported"} else {"launcher_verification_failed"},
        "rustRuntimeGateRetryAfter":if terminal {i64::MAX} else {now+60_000*(1i64<<attempts.saturating_sub(1).min(6))}})
}

fn receipt(row: &Value) -> Option<Value> {
    let config = &row["request_config"];
    let provider = row["provider"].as_str()?;
    if !matches!(provider, "boxd" | "boat") || config["providerConnectionId"].is_string() {
        return None;
    }
    Some(json!({
        "version": 2,
        "provider": provider,
        "machine": row["provider_sandbox_id"].as_str()?,
        "base": row["managed_release_id"].as_str()?,
        "generation": config["runtimeGeneration"].as_i64()?,
        "storage": config["rustRuntimeStorage"]["storageIncarnationId"].as_str()?,
    }))
}

pub(super) fn confirmed(row: &Value) -> bool {
    row["request_config"]["rustRuntimeGateBootVerified"] == true
        && receipt(row)
            .is_some_and(|expected| row["request_config"]["rustVerifiedRuntimeGate"] == expected)
}

/// How long past its due time a repair still counts as on its way. The worker
/// looks every minute and a step takes at most 20 seconds, so a repair this
/// late is not coming: nobody waits for it any longer.
const REPAIR_OVERDUE_MS: i64 = 15 * 60_000;

/// Whether [`RuntimeControl::upgrade_runtime_launchers`] is about to repair
/// this computer's launcher, so a newer runtime the launcher refuses today
/// can still be installed in place. Ends by itself: the repair succeeds
/// ([`confirmed`]), gives up after [`MAX_INSTALL_ATTEMPTS`], or is overdue.
pub(super) fn repairing(row: &Value, now: i64) -> bool {
    let config = &row["request_config"];
    receipt(row).is_some()
        && !confirmed(row)
        && config[crate::computer::MARKER].is_null()
        && config["rustRuntimeGateNeedsRecreation"] != true
        && config["rustRuntimeGateStatus"] != "not-running"
        && config["rustRuntimeGateRetryAfter"]
            .as_i64()
            .is_some_and(|due| now < due.saturating_add(REPAIR_OVERDUE_MS))
}

impl RuntimeControl {
    pub async fn upgrade_runtime_launchers(&self, registry: &Registry) -> Result<(), ApiError> {
        let rows: Vec<Value> = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w
             JOIN zuse_rust_control_owners o ON o.resource_kind='workspace' AND o.resource_id=w.workspace_id
                AND o.backend='rust' AND o.generation::text=w.request_config->>'runtimeGeneration'
             JOIN cloud_managed_bases b ON b.provider=w.provider AND b.release_id=w.managed_release_id
             WHERE w.state='ready' AND w.desired_state='ready' AND w.runtime_state='online'
                AND w.request_config->'rustComputerController' IS NULL
                AND COALESCE((w.request_config->>'rustRuntimeGateNeedsRecreation')::boolean,false)=false
                AND w.provider IN ('boxd','boat','prized') AND w.provider_sandbox_id IS NOT NULL
                AND (w.request_config->>'rustRuntimeGateInstallerVersion' IS DISTINCT FROM '2' OR COALESCE((w.request_config->>'rustRuntimeGateRetryAfter')::bigint,0) <= $2)
                AND w.request_config#>'{runtimeBootstrapReceipt,capabilities}' ? $1",
        )
        .bind(wire::CAPABILITY)
        .bind(chrono::Utc::now().timestamp_millis())
        .fetch_all(&self.pool)
        .await?;
        for row in rows {
            let Some(expected) = receipt(&row) else {
                sqlx::query("UPDATE api_cloud_workspaces SET request_config=request_config||$2 WHERE workspace_id=$1")
                    .bind(required(&row,"workspace_id")?).bind(failure_metadata(&row,chrono::Utc::now().timestamp_millis(),true)).execute(&self.pool).await?;
                continue;
            };
            if confirmed(&row) || blocked(&row) {
                continue;
            }
            let id = required(&row, "workspace_id")?;
            let machine = required(&row, "provider_sandbox_id")?;
            // No DB locks during provider I/O. Never allocate, wake, or restart.
            let upgrade = async {
                let provider = self.resolver(registry).for_workspace(&row).await.ok()?;
                let actual = provider.inspect(machine).await.ok()??;
                if actual.id != machine || actual.state != MachineState::Running {
                    return Some((false, false, false));
                }
                let result = provider.execute(machine, &command()).await.ok()?;
                Some((
                    result.exit_code == 0
                        && result.stdout.trim_ascii() == b"verified-runtime-gate-v2",
                    result.exit_code == 3,
                    true,
                ))
            };
            let outcome = tokio::time::timeout(Duration::from_secs(20), upgrade).await;
            if !matches!(outcome, Ok(Some((true, _, _)))) {
                let unsupported = matches!(outcome, Ok(Some((false, true, _))));
                tracing::warn!(workspace = %id, "Runtime launcher upgrade deferred");
                let metadata = if matches!(outcome, Ok(Some((false, false, false)))) {
                    json!({"rustRuntimeGateRetryAfter":chrono::Utc::now().timestamp_millis()+300_000,"rustRuntimeGateStatus":"not-running"})
                } else {
                    failure_metadata(&row, chrono::Utc::now().timestamp_millis(), unsupported)
                };
                sqlx::query("UPDATE api_cloud_workspaces SET request_config=request_config||$2 WHERE workspace_id=$1 AND provider_sandbox_id=$3")
                    .bind(id).bind(metadata).bind(machine).execute(&self.pool).await?;
                continue;
            }
            let mut tx = self.pool.begin().await?;
            let (current, _, _) =
                locked_workspace_with(&mut tx, id, WorkspaceLock::Command).await?;
            if receipt(&current).as_ref() != Some(&expected) || confirmed(&current) {
                continue;
            }
            sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{rustVerifiedRuntimeGate}',$2)||jsonb_build_object('rustRuntimeGateInstallerVersion',2,'rustRuntimeGateStatus','verified','rustRuntimeGateError',NULL,'rustRuntimeGateBootVerified',true,'rustRuntimeGateAttempts',0,'rustRuntimeGateNeedsRecreation',false) WHERE workspace_id=$1")
                .bind(id).bind(expected).execute(&mut *tx).await?;
            tx.commit().await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_gate_is_local_to_one_root_machine() {
        let mut row = json!({"provider":"boxd", "provider_sandbox_id":"vm", "managed_release_id":"base",
            "request_config":{"runtimeGeneration":1,"rustRuntimeStorage":{"storageIncarnationId":"disk"}}});
        assert!(!confirmed(&row));
        row["request_config"]["rustVerifiedRuntimeGate"] = receipt(&row).unwrap();
        assert!(
            !confirmed(&row),
            "a server receipt alone is not boot verification"
        );
        row["request_config"]["rustRuntimeGateBootVerified"] = json!(true);
        assert!(confirmed(&row));
        for field in ["provider", "provider_sandbox_id", "managed_release_id"] {
            let mut changed = row.clone();
            changed[field] = json!("other");
            assert!(!confirmed(&changed));
        }
        let mut unsupported = row.clone();
        unsupported["provider"] = json!("prized");
        assert!(receipt(&unsupported).is_none());
        fresh_machine(&mut row["request_config"]);
        assert!(!confirmed(&row));
        assert!(command().contains("def verified_runtime"));
    }
    #[test]
    fn a_repair_is_awaited_only_while_it_can_still_happen() {
        let mut row = json!({"provider":"boxd", "provider_sandbox_id":"vm", "managed_release_id":"base",
            "request_config":{"runtimeGeneration":1,"rustRuntimeStorage":{"storageIncarnationId":"disk"}}});
        assert!(!repairing(&row, 1000), "nothing is due yet");
        row["request_config"]["rustRuntimeGateRetryAfter"] = json!(1000);
        assert!(repairing(&row, 1000));
        assert!(!repairing(&row, 1000 + REPAIR_OVERDUE_MS), "overdue");
        // Every failure but the last keeps it on its way.
        for attempt in 1..=MAX_INSTALL_ATTEMPTS {
            let failed = failure_metadata(&row, 1000, false);
            for (key, value) in failed.as_object().unwrap() {
                row["request_config"][key] = value.clone();
            }
            assert_eq!(
                repairing(&row, 1000),
                attempt < MAX_INSTALL_ATTEMPTS,
                "after failure {attempt}"
            );
        }
        fresh_machine(&mut row["request_config"]);
        row["request_config"]["rustRuntimeGateRetryAfter"] = json!(1000);
        let mut own = row.clone();
        own["request_config"]["providerConnectionId"] = json!("custom");
        assert!(!repairing(&own, 1000), "not a machine the repair may touch");
        row["request_config"]["rustVerifiedRuntimeGate"] = receipt(&row).unwrap();
        row["request_config"]["rustRuntimeGateBootVerified"] = json!(true);
        assert!(!repairing(&row, 1000), "repaired");
    }
    #[test]
    fn review_launcher_failures_back_off_and_stop_after_five_attempts() {
        let mut row = json!({"request_config":{}});
        for (attempt, delay) in [(1, 60_000), (2, 120_000), (3, 240_000), (4, 480_000)] {
            let metadata = failure_metadata(&row, 1000, false);
            assert_eq!(metadata["rustRuntimeGateAttempts"], attempt);
            assert_eq!(metadata["rustRuntimeGateRetryAfter"], 1000 + delay);
            assert_eq!(metadata["rustRuntimeGateNeedsRecreation"], false);
            row["request_config"] = metadata;
        }
        let final_attempt = failure_metadata(&row, 1000, false);
        assert_eq!(final_attempt["rustRuntimeGateNeedsRecreation"], true);
        assert_eq!(final_attempt["rustRuntimeGateStatus"], "needs-recreation");
        assert_eq!(final_attempt["rustRuntimeGateRetryAfter"], i64::MAX);
        assert_eq!(
            failure_metadata(&json!({}), 1000, true)["rustRuntimeGateNeedsRecreation"],
            true
        );
    }
}
