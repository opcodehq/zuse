use super::*;
use zuse_protocol::cloud_catalog::MANAGED_INFERENCE_CAPABILITY;

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct InferenceGrant {
    pub(crate) computer: String,
    pub(crate) owner: String,
    generation: i64,
    gateway_epoch: i64,
    recipient_thumbprint: String,
    /// Written for a server older than INF-16, which compares it. Not compared
    /// here: a sleep and a wake each set a new one, and the computer that
    /// comes back is the same, with this grant still in its memory.
    lifecycle_operation: Option<String>,
    member: Option<String>,
    pub(crate) exp: i64,
}

fn eligible(row: &Value, now: i64) -> bool {
    let config = &row["request_config"];
    !blocked(row)
        && row["desired_state"] == "ready"
        && config["cloudMailboxLifecyclePending"]["action"] != "archive"
        && config["cloudMailboxLifecycleDelivered"]["action"] != "archive"
        && !matches!(row["state"].as_str(), Some("pausing" | "paused" | "failed"))
        && config["rustManagedInferenceVersion"] == 1
        && config["runtimeBootstrapReceipt"]["inferenceOwnerId"].is_string()
        && config["runtimeBootstrapReceipt"]["inferenceOwnerId"] == row["account_id"]
        && config["runtimeCredentialExpiresAtMs"]
            .as_i64()
            .is_some_and(|expiry| expiry > now)
        && row["provider_sandbox_id"].is_string()
        && row["runtime_credential_hash"].is_string()
        && enrollment_matches(row)
        && crate::runtime::capabilities::RuntimeCapabilities::recorded(row)
            .has(MANAGED_INFERENCE_CAPABILITY)
}
fn rejected_grant() -> ApiError {
    ApiError::unauthorized("inference_workload_grant_rejected")
}

impl RuntimeControl {
    /// What the relay of model requests works on, in the process that serves
    /// the computers' connections.
    pub fn configure_managed_inference(&self, store: &crate::store::Store) -> anyhow::Result<()> {
        if let Some(inference) = &store.inference {
            self.inference_store
                .set(store.clone())
                .map_err(|_| anyhow::anyhow!("managed inference already configured"))?;
            let known = self.inference.get_or_init(|| inference.clone());
            anyhow::ensure!(
                std::sync::Arc::ptr_eq(known, inference),
                "managed inference already configured"
            );
        }
        Ok(())
    }

    pub(in crate::runtime) async fn require_managed_inference_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        self.inference
            .get()
            .ok_or_else(|| ApiError::unavailable("managed_inference_disabled"))?
            .authorize(owner)?;
        crate::inference::require_credit_eligible(tx, owner, now).await
    }

    pub(super) async fn issue_inference_token(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        generation: i64,
        epoch: i64,
        expires: i64,
        now: i64,
    ) -> Result<zeroize::Zeroizing<String>, ApiError> {
        let owner = required(row, "account_id")?;
        if !eligible(row, now) {
            return Err(rejected_grant());
        }
        self.require_managed_inference_tx(tx, owner, now).await?;
        crate::billing::require_creator_capacity(tx, row, now).await?;
        let config = &row["request_config"];
        let claims = InferenceGrant {
            computer: required(row, "workspace_id")?.into(),
            owner: owner.into(),
            generation,
            gateway_epoch: epoch,
            recipient_thumbprint: required(config, "runtimeCredentialKeyThumbprint")?.into(),
            lifecycle_operation: config["rustLifecycleOperation"]["id"]
                .as_str()
                .map(str::to_owned),
            member: creator_membership(config).map(str::to_owned),
            exp: expires / 1000,
        };
        self.signer
            .inference_grant(&claims)
            .map(zeroize::Zeroizing::new)
    }

    /// A grant issued to another start of the computer than the one that holds
    /// this connection is refused. That it is this computer's at all is
    /// checked where the grant is read (`inference::principal`).
    pub(crate) fn require_grant_of_channel(
        &self,
        token: &str,
        channel: &crate::gateway::Grant,
    ) -> Result<(), ApiError> {
        let grant = self.signer.verify_inference_grant(token)?;
        if (grant.generation, grant.gateway_epoch) != (channel.generation, channel.epoch) {
            tracing::warn!(workspace = %channel.workspace, reason = "connection_replaced", "Credit grant refused");
            return Err(rejected_grant());
        }
        Ok(())
    }

    pub(crate) async fn inference_grant_access(
        &self,
        token: &str,
    ) -> Result<InferenceGrant, ApiError> {
        let grant = self.signer.verify_inference_grant(token)?;
        if let Some(org) = grant.owner.strip_prefix("organization:") {
            // Read the current creator through the same live organization access
            // path that fences provider grants, then compare the immutable binding.
            let (access, _) = self
                .scope_access(&grant.computer, None, true)
                .await?
                .ok_or_else(rejected_grant)?;
            if access.scope.organization_id() != Some(org)
                || access.membership.as_ref().map(|m| m.id.as_str()) != grant.member.as_deref()
            {
                return Err(rejected_grant());
            }
        }
        let mut tx = self.pool.begin().await?;
        grant.validate_tx(&mut tx).await?;
        tx.commit().await?;
        Ok(grant)
    }
}

impl InferenceGrant {
    /// The computer creator's workspace membership, for per-member limits.
    pub(crate) fn member(&self) -> Option<&str> {
        self.member.as_deref()
    }
    pub(crate) async fn validate_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
    ) -> Result<(), ApiError> {
        let (row, generation, epoch) = locked_workspace(tx, &self.computer).await?;
        let config = &row["request_config"];
        let now = chrono::Utc::now().timestamp_millis();
        // Only the first one that holds is logged; never the grant itself.
        let refused = [
            (self.exp <= now / 1000, "grant_expired"),
            (
                (self.generation, self.gateway_epoch) != (generation, epoch),
                "computer_replaced",
            ),
            (
                config["runtimeCredentialKeyThumbprint"] != self.recipient_thumbprint,
                "key_replaced",
            ),
            (row["account_id"] != self.owner, "owner_changed"),
            (
                self.member.as_deref() != creator_membership(config),
                "member_changed",
            ),
            (blocked(&row), "computer_gone"),
            (row["desired_state"] != "ready", "computer_not_ready"),
            (
                !row["runtime_credential_hash"].is_string(),
                "credential_revoked",
            ),
            (
                config["runtimeCredentialExpiresAtMs"]
                    .as_i64()
                    .is_none_or(|expiry| expiry <= now),
                "credential_expired",
            ),
            (!eligible(&row, now), "not_eligible"),
        ];
        if let Some((_, reason)) = refused.into_iter().find(|(refused, _)| *refused) {
            tracing::warn!(workspace = %self.computer, reason, "Credit grant refused");
            return Err(rejected_grant());
        }
        crate::inference::require_credit_eligible(tx, &self.owner, now).await?;
        crate::billing::require_creator_capacity(tx, &row, now).await
    }
}
