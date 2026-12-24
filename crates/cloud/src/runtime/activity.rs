//! Durable inactivity deadlines advance only for meaningful user work. Passive
//! subscriptions, gateway heartbeat traffic and replayed receipts are not activity.
use super::*;

/// Gateway writes and running progress may coalesce within this interval. The
/// idle scheduler adds the same grace so the last coalesced input gets a full
/// idle timeout, including across API restarts.
pub(crate) const COALESCE_MS: i64 = 15_000;

#[derive(Deserialize)]
struct RequestMetadata {
    id: u64,
    method: Option<String>,
    #[serde(default)]
    cancel: bool,
}

pub(crate) fn meaningful_rpc(payload: &zuse_protocol::cloud_gateway::Payload) -> bool {
    let text = match payload {
        zuse_protocol::cloud_gateway::Payload::Text(text) => text.as_str(),
        zuse_protocol::cloud_gateway::Payload::Binary(bytes) => {
            let Ok(text) = std::str::from_utf8(bytes) else {
                return false;
            };
            text
        }
    };
    if text.len() > zuse_protocol::cloud_gateway::MAX_PAYLOAD {
        return false;
    }
    text.lines()
        .filter_map(|line| serde_json::from_str::<RequestMetadata>(line).ok())
        .any(|request| {
            let _ = request.id;
            !request.cancel
                && request
                    .method
                    .as_deref()
                    .is_some_and(|method| zuse_protocol::methods::spec(method).activity)
        })
}

impl RuntimeControl {
    /// Called while the caller owns the workspace row lock. This does not bump
    /// revision or updated_at: activity must not emit history revalidation events.
    pub(in crate::runtime) async fn record_activity_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        now: i64,
        force: bool,
    ) -> Result<(), ApiError> {
        let generation = row["request_config"]["runtimeGeneration"]
            .as_i64()
            .unwrap_or(1);
        let epoch = row["request_config"]["gatewayEpoch"]
            .as_i64()
            .unwrap_or(generation);
        sqlx::query("UPDATE api_cloud_workspaces w SET last_activity_at=GREATEST(COALESCE(last_activity_at,0),$4),next_action_at=CASE WHEN request_config->>'runtimeReleaseChangeRequested'='true' OR request_config->'runtimeActivation'->>'phase' IN ('preparing','launching','confirming','rolling-back') THEN next_action_at ELSE GREATEST(COALESCE(next_action_at,0),$5) END WHERE workspace_id=$1 AND state='ready' AND desired_state='ready' AND COALESCE((request_config->>'runtimeGeneration')::bigint,1)=$2 AND COALESCE((request_config->>'gatewayEpoch')::bigint,COALESCE((request_config->>'runtimeGeneration')::bigint,1))=$3 AND EXISTS(SELECT 1 FROM zuse_rust_control_owners o WHERE o.resource_kind='workspace' AND o.resource_id=w.workspace_id AND o.backend='rust' AND o.generation=$2) AND ($6 OR COALESCE(last_activity_at,0)<=$7)")
            .bind(required(row,"workspace_id")?).bind(generation).bind(epoch).bind(now)
            .bind(now.saturating_add(self.idle_ms).saturating_add(COALESCE_MS))
            .bind(force).bind(now.saturating_sub(COALESCE_MS)).execute(&mut **tx).await?;
        Ok(())
    }

    /// A turn the computer started itself (an Intern, an automation) is
    /// running. The guest beats while it runs, so idle sleep waits for it as
    /// it waits for a server-admitted command.
    pub async fn runtime_activity(
        &self,
        id: &str,
        credential: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        let mut tx = self.pool.begin().await?;
        let (workspace, _, _) = locked_workspace(&mut tx, id).await?;
        super::mailbox::runtime_auth(&workspace, credential, now)?;
        self.record_activity_tx(&mut tx, &workspace, now, false)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// The first meaningful frame after a quiet interval is persisted before
    /// forwarding. Pause admission and this write share ownership/row lock order.
    /// The person's ticket (`grant.expires_at`) is for opening the connection
    /// and is over after a minute. While the connection is open the gateway
    /// checks who holds it, so what they do on it counts however long ago
    /// they opened it.
    pub(crate) async fn record_gateway_activity(
        &self,
        grant: &crate::gateway::Grant,
        now: i64,
    ) -> Result<bool, ApiError> {
        if grant.runtime
            || grant.protocol != zuse_protocol::cloud_gateway::RUST_PROTOCOL
            || grant.permission != "edit"
        {
            return Ok(false);
        }
        let mut tx = self.pool.begin().await?;
        let (row, generation, epoch) =
            locked_workspace_with(&mut tx, &grant.workspace, WorkspaceLock::Command).await?;
        if generation != grant.generation
            || epoch != grant.epoch
            || row["state"] != "ready"
            || row["desired_state"] != "ready"
            || row["request_config"]["runtimeRpcProtocol"] != zuse_protocol::cloud_gateway::RUST_RPC
        {
            return Ok(false);
        }
        self.record_activity_tx(&mut tx, &row, now, true).await?;
        tx.commit().await?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_protocol::cloud_gateway::Payload;
    #[test]
    fn actual_user_requests_extend_idle_deadline_but_watches_and_transport_do_not() {
        for method in [
            "WriteTerminal",
            "OpenTerminal",
            "CloseTerminal",
            "QueueCommand",
            "WriteWorkspaceFile",
            "SwitchRef",
            "RunProjectAction",
            "PublishOutput",
            "UnpublishOutput",
            "SetOutputVisibility",
            "FocusChat",
        ] {
            let wire =
                json!({"id":1,"method":method,"params":{"text":"opaque-user-content"}}).to_string();
            assert!(meaningful_rpc(&Payload::Text(wire.clone())), "{method}");
            assert!(
                meaningful_rpc(&Payload::Binary(wire.into_bytes())),
                "{method}"
            );
        }
        for method in [
            "SubscribeTerminal",
            "ResizeTerminal",
            "WatchDocMessages",
            "WatchSessions",
            "WatchChatConfig",
            "WatchWorkspaceFiles",
            "WatchPreviews",
            "ListPublications",
            "CloudHistory",
            "ListTerminals",
            "ReadWorkspaceFile",
            "RenewQueuedMessageEdit",
            "EngineReady",
            "UnknownMethod",
        ] {
            assert!(
                !meaningful_rpc(&Payload::Text(
                    json!({"id":1,"method":method,"params":{}}).to_string()
                )),
                "{method}"
            );
        }
        for payload in [
            "ping",
            "{}",
            "{\"id\":1,\"cancel\":true}",
            "{\"id\":1,\"method\":\"WriteTerminal\",\"cancel\":true}",
            "{\"method\":\"WriteTerminal\"}",
        ] {
            assert!(!meaningful_rpc(&Payload::Text(payload.into())));
        }
        assert!(!meaningful_rpc(&Payload::Binary(vec![0xff, 0x00])));
        assert!(meaningful_rpc(&Payload::Text(
            "{\"id\":1,\"method\":\"SubscribeTerminal\"}\n{\"id\":2,\"method\":\"WriteTerminal\"}"
                .into()
        )));
    }
}
