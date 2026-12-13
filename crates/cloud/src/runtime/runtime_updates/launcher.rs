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
    receipt(row)
        .is_some_and(|expected| row["request_config"]["rustVerifiedRuntimeGate"] == expected)
}

impl RuntimeControl {
    pub async fn upgrade_runtime_launchers(&self, registry: &Registry) -> Result<(), ApiError> {
        let rows: Vec<Value> = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w
             JOIN zuse_rust_control_owners o ON o.resource_kind='workspace' AND o.resource_id=w.workspace_id
                AND o.backend='rust' AND o.generation::text=w.request_config->>'runtimeGeneration'
             JOIN cloud_managed_bases b ON b.provider=w.provider AND b.release_id=w.managed_release_id
             WHERE w.state='ready' AND w.desired_state='ready' AND w.runtime_state='online'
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
                sqlx::query("UPDATE api_cloud_workspaces SET request_config=request_config||jsonb_build_object('rustRuntimeGateInstallerVersion',2,'rustRuntimeGateStatus','unsupported','rustRuntimeGateError','launcher_layout_unsupported','rustRuntimeGateRetryAfter',$2::bigint) WHERE workspace_id=$1")
                    .bind(required(&row,"workspace_id")?).bind(chrono::Utc::now().timestamp_millis()+6*60*60_000).execute(&self.pool).await?;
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
                    return Some((false, false));
                }
                let result = provider.execute(machine, &command()).await.ok()?;
                Some((
                    result.exit_code == 0
                        && result.stdout.trim_ascii() == b"verified-runtime-gate-v2",
                    result.exit_code == 3,
                ))
            };
            let outcome = tokio::time::timeout(Duration::from_secs(20), upgrade).await;
            if !matches!(outcome, Ok(Some((true, _)))) {
                let unsupported = matches!(outcome, Ok(Some((false, true))));
                let retry = if unsupported { 6 * 60 * 60_000 } else { 60_000 };
                tracing::warn!(workspace = %id, "Runtime launcher upgrade deferred");
                // Unsupported/unsafe layouts need operator attention, not a
                // provider exec on every sweep. Metadata never changes command revision.
                sqlx::query("UPDATE api_cloud_workspaces SET request_config=request_config||jsonb_build_object('rustRuntimeGateRetryAfter',$2::bigint,'rustRuntimeGateInstallerVersion',2,'rustRuntimeGateStatus',$4::text,'rustRuntimeGateError','launcher_verification_failed') WHERE workspace_id=$1 AND provider_sandbox_id=$3")
                    .bind(id).bind(chrono::Utc::now().timestamp_millis() + retry).bind(machine).bind(if unsupported {"unsupported"} else {"deferred"})
                    .execute(&self.pool).await?;
                continue;
            }
            let mut tx = self.pool.begin().await?;
            let (current, _, _) =
                locked_workspace_with(&mut tx, id, WorkspaceLock::Command).await?;
            if receipt(&current).as_ref() != Some(&expected) || confirmed(&current) {
                continue;
            }
            sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{rustVerifiedRuntimeGate}',$2)||jsonb_build_object('rustRuntimeGateInstallerVersion',2,'rustRuntimeGateStatus','verified','rustRuntimeGateError',NULL) WHERE workspace_id=$1")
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
}
