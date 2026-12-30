use crate::{access::Access, error::ApiError};
use serde_json::{Value, json};
use sqlx::{PgPool, Row};

pub(crate) mod computers;

#[derive(Clone)]
pub struct Store {
    pub(crate) account_computers: std::sync::Arc<computers::AccountComputers>,
    pub(crate) bases: std::sync::Arc<crate::managed_bases::verified::VerifiedBases>,
    /// When [`crate::routes`] last checked every part of the database.
    pub(crate) checked: std::sync::Arc<std::sync::Mutex<Option<std::time::Instant>>>,
    pub(crate) machines: std::sync::Arc<
        crate::db::held::Held<std::sync::Arc<crate::computers::machine::SharedMachine>>,
    >,
    pub(crate) inference_writer: Option<PgPool>,
    pub(crate) inference: Option<std::sync::Arc<crate::inference::Inference>>,
    pub(crate) boundless: Option<std::sync::Arc<crate::boundless::BoundlessControl>>,
    pub account_deletions: Option<std::sync::Arc<crate::account_deletion::AccountDeletions>>,
    pub(crate) workspace_writer: Option<PgPool>,
    pub(crate) workspace_directory:
        Option<std::sync::Arc<crate::github::native::organizations::WorkosDirectory>>,
    pub(crate) staging_candidate:
        Option<std::sync::Arc<crate::managed_bases::candidate::StagingBasePin>>,
    pub(crate) events: Option<std::sync::Arc<crate::events::hub::Hub>>,
    pub(crate) connections: Option<std::sync::Arc<crate::connections::ConnectionControl>>,
    pub(crate) computers: Option<std::sync::Arc<crate::computers::ComputerControl>>,
    pub devices: Option<std::sync::Arc<crate::devices::Authority>>,
    pub(crate) plugins: Option<std::sync::Arc<crate::plugins::PluginControl>>,
    /// Set only when [`crate::phones::FLAG`] is on.
    pub(crate) phones: Option<std::sync::Arc<crate::phones::Phones>>,
    /// Set only when [`crate::provider_connections::FLAG`] is on.
    pub(crate) provider_connections:
        Option<std::sync::Arc<crate::provider_connections::ProviderConnections>>,
    pub(crate) images: Option<std::sync::Arc<crate::images::ImageControl>>,
    pub(crate) github: Option<std::sync::Arc<crate::github::LegacyGithub>>,
    pub(crate) github_joining:
        Option<std::sync::Arc<crate::github::native::organizations::Joining>>,
    pub(crate) github_native: Option<std::sync::Arc<crate::github::native::NativeGithub>>,
    pub(crate) projects: Option<std::sync::Arc<crate::projects::ProjectControl>>,
    pub(crate) project_templates: std::sync::Arc<std::collections::BTreeMap<String, String>>,
    pub(crate) billing: Option<std::sync::Arc<crate::billing::BillingControl>>,
    /// Set whenever links can be stopped; whether new ones can be made and
    /// opened depends on [`crate::shared_chats::FLAG`].
    pub shared_chats: Option<std::sync::Arc<crate::shared_chats::SharedChats>>,
    pub(crate) pool: PgPool,
    pub(crate) transcripts: Option<std::sync::Arc<crate::transcript::Reader>>,
}

/// Private persistence row. Never serialize this object into a response.
pub struct Workspace {
    pub(crate) row: Value,
}

impl Store {
    pub async fn verify_pending_host_link(
        &self,
        account: &str,
        id: &str,
        environment: &str,
        public_jwk: &Value,
        proof: &str,
        issuer: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        let challenge:Option<String>=sqlx::query_scalar("SELECT challenge FROM api_link_challenges WHERE challenge_id=$1 AND account_id=$2 AND relay_issuer=$3 AND consumed_at IS NULL AND expires_at>$4").bind(id).bind(account).bind(issuer).bind(now).fetch_optional(&self.pool).await?;
        crate::host_link::verify(
            proof,
            public_jwk,
            environment,
            &challenge.ok_or_else(|| ApiError::unauthorized("invalid_link_challenge"))?,
            issuer,
            now,
        )?;
        let existing:Option<(String,Option<String>,String)>=sqlx::query_as("SELECT account_id,org_id,environment_public_key FROM api_environments WHERE environment_id=$1").bind(environment).fetch_optional(&self.pool).await?;
        if let Some((owner, org, key)) = existing {
            let key: Value = serde_json::from_str(&key)
                .map_err(|_| ApiError::conflict("environment_identity_conflict"))?;
            if owner != account || org.is_some() || key != *public_jwk {
                return Err(ApiError::conflict("environment_identity_conflict"));
            }
        }
        Ok(())
    }

    /// Finalize a verified host link only after its public transport is prepared.
    /// Credential and consumed challenge commit together; failures roll back both.
    pub async fn finish_native_host_link(
        &self,
        account: &str,
        id: &str,
        environment: &str,
        public_jwk: &Value,
        proof: &str,
        issuer: &str,
        label: &str,
        http: &str,
        ws: &str,
        now: i64,
    ) -> Result<String, ApiError> {
        self.finish_native_host_link_with_tunnel(
            account,
            id,
            environment,
            public_jwk,
            proof,
            issuer,
            label,
            http,
            ws,
            now,
            None,
        )
        .await
    }

    pub async fn finish_native_host_link_with_tunnel(
        &self,
        account: &str,
        id: &str,
        environment: &str,
        public_jwk: &Value,
        proof: &str,
        issuer: &str,
        label: &str,
        http: &str,
        ws: &str,
        now: i64,
        allocation: Option<&crate::tunnels::Allocation>,
    ) -> Result<String, ApiError> {
        use sha2::{Digest, Sha256};
        if environment.is_empty()
            || environment.len() > 256
            || label.is_empty()
            || label.len() > 128
            || label.chars().any(char::is_control)
        {
            return Err(ApiError::bad_request("invalid_environment"));
        }
        let h = reqwest::Url::parse(http)
            .map_err(|_| ApiError::bad_request("invalid_host_endpoint"))?;
        let w =
            reqwest::Url::parse(ws).map_err(|_| ApiError::bad_request("invalid_host_endpoint"))?;
        if h.scheme() != "https"
            || w.scheme() != "wss"
            || h.host_str() != w.host_str()
            || h.port_or_known_default() != w.port_or_known_default()
            || [&h, &w].iter().any(|u| {
                u.host_str().is_none()
                    || !u.username().is_empty()
                    || u.password().is_some()
                    || u.query().is_some()
                    || u.fragment().is_some()
                    || u.path() != "/"
            })
        {
            return Err(ApiError::bad_request("invalid_host_endpoint"));
        }
        let mut tx = self.pool.begin().await?;
        let challenge:Option<String>=sqlx::query_scalar("SELECT challenge FROM api_link_challenges WHERE challenge_id=$1 AND account_id=$2 AND relay_issuer=$3 AND consumed_at IS NULL AND expires_at>$4 FOR UPDATE")
            .bind(id).bind(account).bind(issuer).bind(now).fetch_optional(&mut *tx).await?;
        let challenge =
            challenge.ok_or_else(|| ApiError::unauthorized("invalid_link_challenge"))?;
        crate::host_link::verify(proof, public_jwk, environment, &challenge, issuer, now)?;
        let written=sqlx::query("INSERT INTO api_environments(environment_id,account_id,provider_kind,label,environment_public_key,http_base_url,ws_base_url,linked_at,wire_protocol_version,capabilities,service_state) VALUES ($1,$2,'desktop',$3,$4,$5,$6,$7,1,$8,'starting') ON CONFLICT(environment_id) DO UPDATE SET label=EXCLUDED.label,http_base_url=EXCLUDED.http_base_url,ws_base_url=EXCLUDED.ws_base_url WHERE api_environments.account_id=EXCLUDED.account_id AND api_environments.org_id IS NULL AND api_environments.environment_public_key::jsonb=EXCLUDED.environment_public_key::jsonb")
            .bind(environment).bind(account).bind(label).bind(public_jwk.to_string()).bind(http).bind(ws).bind(now).bind(json!({"version":1,"features":["zuse-rpc-json-v1"]})).execute(&mut *tx).await?;
        if written.rows_affected() != 1 {
            return Err(ApiError::conflict("environment_identity_conflict"));
        }
        let credential = format!(
            "zenv_{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let hash = format!("{:x}", Sha256::digest(credential.as_bytes()));
        // One row per app: the new credential replaces the previous one, which stops working.
        sqlx::query("DELETE FROM api_environment_credentials WHERE environment_id=$1")
            .bind(environment)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO api_environment_credentials(credential_id,environment_id,account_id,credential_hash,created_at,revoked_at) VALUES ($1,$2,$3,$4,$5,NULL)").bind(uuid::Uuid::new_v4().to_string()).bind(environment).bind(account).bind(hash).bind(now).execute(&mut *tx).await?;
        sqlx::query("UPDATE api_link_challenges SET consumed_at=$1 WHERE challenge_id=$2")
            .bind(now)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        if let Some(allocation) = allocation {
            sqlx::query("UPDATE api_environments SET tunnel_hostname=$1,tunnel_id=$2,dns_record_id=$3,tunnel_status='ready' WHERE environment_id=$4 AND account_id=$5").bind(&allocation.hostname).bind(&allocation.tunnel_id).bind(&allocation.dns_record_id).bind(environment).bind(account).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(credential)
    }

    pub async fn consume_native_link_proof(
        &self,
        account: &str,
        id: &str,
        environment: &str,
        public_jwk: &Value,
        proof: &str,
        issuer: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        let mut transaction = self.pool.begin().await?;
        let challenge:Option<String>=sqlx::query_scalar("SELECT challenge FROM api_link_challenges WHERE challenge_id=$1 AND account_id=$2 AND relay_issuer=$3 AND consumed_at IS NULL AND expires_at>$4 FOR UPDATE")
            .bind(id).bind(account).bind(issuer).bind(now).fetch_optional(&mut *transaction).await?;
        let challenge =
            challenge.ok_or_else(|| ApiError::unauthorized("invalid_link_challenge"))?;
        crate::host_link::verify(proof, public_jwk, environment, &challenge, issuer, now)?;
        sqlx::query("UPDATE api_link_challenges SET consumed_at=$1 WHERE challenge_id=$2")
            .bind(now)
            .bind(id)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn create_native_link_challenge(
        &self,
        account: &str,
        issuer: &str,
        now: i64,
    ) -> Result<Value, ApiError> {
        let id = uuid::Uuid::new_v4().to_string();
        let challenge = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let expires = now.saturating_add(300000);
        sqlx::query("INSERT INTO api_link_challenges (challenge_id,account_id,challenge,relay_issuer,expires_at,consumed_at) VALUES ($1,$2,$3,$4,$5,NULL)").bind(&id).bind(account).bind(&challenge).bind(issuer).bind(expires).execute(&self.pool).await?;
        Ok(json!({"challengeId":id,"challenge":challenge,"apiIssuer":issuer,"expiresAt":expires}))
    }
    pub async fn heartbeat_native_environment(
        &self,
        environment: &str,
        credential: &str,
        body: &Value,
        now: i64,
    ) -> Result<(), ApiError> {
        use sha2::{Digest, Sha256};
        if !credential.starts_with("zenv_") || credential.len() > 8192 {
            return Err(ApiError::unauthorized("invalid_environment_credential"));
        }
        let version = body["runtimeVersion"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 128)
            .ok_or_else(|| ApiError::bad_request("invalid_runtime_version"))?;
        let state = body["serviceState"]
            .as_str()
            .filter(|s| matches!(*s, "starting" | "healthy" | "offline"))
            .ok_or_else(|| ApiError::bad_request("invalid_service_state"))?;
        let features = body["capabilities"]["features"]
            .as_array()
            .filter(|a| {
                a.len() <= 128 && a.iter().all(|v| v.as_str().is_some_and(|s| s.len() <= 128))
            })
            .ok_or_else(|| ApiError::bad_request("invalid_capabilities"))?;
        if body["wireProtocolVersion"] != 1 || !features.iter().any(|f| f == "zuse-rpc-json-v1") {
            return Err(ApiError::bad_request("unsupported_host_protocol"));
        }
        let hash = format!("{:x}", Sha256::digest(credential.as_bytes()));
        let result=sqlx::query("UPDATE api_environments e SET last_seen_at=$1,runtime_version=$2,wire_protocol_version=1,capabilities=$3,service_state=$4 WHERE environment_id=$5 AND EXISTS(SELECT 1 FROM api_environment_credentials c WHERE c.environment_id=e.environment_id AND c.account_id=e.account_id AND c.credential_hash=$6 AND c.revoked_at IS NULL)")
            .bind(now).bind(version).bind(&body["capabilities"]).bind(state).bind(environment).bind(hash).execute(&self.pool).await?;
        if result.rows_affected() != 1 {
            return Err(ApiError::unauthorized("invalid_environment_credential"));
        }
        Ok(())
    }

    pub async fn native_connection_target(
        &self,
        account: &str,
        environment: &str,
        thumbprint: &str,
    ) -> Result<Value, ApiError> {
        let registered: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM api_devices WHERE account_id=$1 AND dpop_thumbprint=$2)",
        )
        .bind(account)
        .bind(thumbprint)
        .fetch_one(&self.pool)
        .await?;
        if !registered {
            return Err(ApiError::forbidden("device_not_registered"));
        }
        let target:Option<Value>=sqlx::query_scalar("SELECT jsonb_build_object('httpBaseUrl',http_base_url,'wsBaseUrl',ws_base_url,'wireProtocolVersion',wire_protocol_version,'capabilities',capabilities,'serviceState',service_state,'lastSeenAt',last_seen_at) FROM api_environments WHERE environment_id=$1 AND account_id=$2 AND org_id IS NULL").bind(environment).bind(account).fetch_optional(&self.pool).await?;
        target.ok_or_else(|| ApiError::not_found("environment_not_found"))
    }

    pub async fn register_native_device(
        &self,
        id: &str,
        account: &str,
        platform: &str,
        push: Option<&str>,
        jwk: &Value,
        thumbprint: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        let result = sqlx::query("INSERT INTO api_devices (device_id,account_id,platform,push_token,dpop_jwk,dpop_thumbprint,updated_at) VALUES ($1,$2,$3,$4,$5,$6,$7) ON CONFLICT (device_id) DO UPDATE SET platform=EXCLUDED.platform,push_token=EXCLUDED.push_token,dpop_jwk=EXCLUDED.dpop_jwk,updated_at=EXCLUDED.updated_at WHERE api_devices.account_id=EXCLUDED.account_id AND api_devices.dpop_thumbprint=EXCLUDED.dpop_thumbprint")
            .bind(id).bind(account).bind(platform).bind(push).bind(jwk).bind(thumbprint).bind(now).execute(&self.pool).await?;
        if result.rows_affected() != 1 {
            return Err(ApiError::conflict("device_identity_conflict"));
        }
        Ok(())
    }

    /// Call only after cryptographic proof validation. The primary key makes
    /// proof consumption atomic across API workers and concurrent requests.
    pub async fn consume_device_proof(
        &self,
        thumbprint: &str,
        jti: &str,
        issued_at: i64,
        now: i64,
    ) -> Result<(), ApiError> {
        if thumbprint.len() != 43
            || jti.is_empty()
            || jti.len() > 256
            || issued_at < now.saturating_sub(120_000)
            || issued_at > now.saturating_add(30_000)
        {
            return Err(ApiError::unauthorized("invalid_dpop_proof"));
        }
        let consumed = sqlx::query(
            "INSERT INTO api_dpop_proofs (thumbprint,jti,issued_at,expires_at) SELECT $1,$2,$3,$4 WHERE NOT EXISTS (SELECT 1 FROM api_revoked_dpop_keys WHERE thumbprint=$1) ON CONFLICT (thumbprint,jti) DO NOTHING",
        )
        .bind(thumbprint).bind(jti).bind(issued_at).bind(now.saturating_add(300_000))
        .execute(&self.pool).await?;
        if consumed.rows_affected() != 1 {
            return Err(ApiError::unauthorized("dpop_replayed_or_revoked"));
        }
        Ok(())
    }

    /// Explicit public projection: keys, endpoints and host credentials stay private.
    pub async fn personal_environments(&self, account: &str) -> Result<Vec<Value>, ApiError> {
        sqlx::query_scalar::<_, Value>(
            "SELECT jsonb_build_object('environmentId', environment_id, 'label', label, 'providerKind', provider_kind, 'wireProtocolVersion', wire_protocol_version, 'capabilities', capabilities) FROM api_environments WHERE account_id=$1 AND org_id IS NULL ORDER BY linked_at DESC, environment_id",
        )
        .bind(account)
        .fetch_all(&self.pool)
        .await
        .map_err(Into::into)
    }

    /// One-shot read-only catalog (operator commands and tests). Long-running
    /// processes pass [`crate::db::ProcessDb::read_only_pool`] to
    /// [`Self::from_pool`] instead, so the connection stays in their budget.
    pub async fn connect_read_only(url: &str) -> anyhow::Result<Self> {
        Ok(Self::from_pool(crate::db::read_only_pool(url).await?))
    }

    pub fn from_pool(pool: PgPool) -> Self {
        Self {
            account_computers: Default::default(),
            bases: Default::default(),
            checked: Default::default(),
            machines: std::sync::Arc::new(crate::db::held::Held::new(8 << 20)),
            account_deletions: None,
            workspace_writer: Some(pool.clone()),
            workspace_directory: None,
            staging_candidate: None,
            events: None,
            connections: None,
            computers: None,
            devices: None,
            plugins: None,
            provider_connections: None,
            phones: None,
            shared_chats: None,
            pool,
            billing: None,
            inference_writer: None,
            inference: None,
            boundless: None,
            images: None,
            projects: None,
            github: None,
            github_native: None,
            github_joining: None,
            project_templates: Default::default(),
            transcripts: None,
        }
    }

    pub async fn ready(&self) -> Result<(), ApiError> {
        if let Some(plugins) = &self.plugins {
            plugins.ready().await?;
        }
        if let Some(connections) = &self.provider_connections {
            connections.ready().await?;
        }
        let present: bool = sqlx::query_scalar("SELECT to_regclass('api_cloud_workspaces') IS NOT NULL AND to_regclass('api_entitlements') IS NOT NULL AND to_regclass('api_machines') IS NOT NULL")
            .fetch_one(&self.pool).await?;
        if !present {
            return Err(ApiError::unavailable("cloud_schema_not_ready"));
        }
        if let Some(github) = &self.github_native {
            github.ready().await?;
        }
        if let Some(joining) = &self.github_joining {
            joining.ready().await?;
        }
        if self.images.is_some() {
            let ready:bool=sqlx::query_scalar("SELECT to_regclass('zuse_rust_image_operations') IS NOT NULL AND to_regclass('zuse_rust_control_owners') IS NOT NULL AND to_regclass('api_provider_price_schedule') IS NOT NULL").fetch_one(&self.pool).await?;
            if !ready {
                return Err(ApiError::unavailable("cloud_image_schema_not_ready"));
            }
        }
        if self.transcripts.is_some() {
            let ready: bool = sqlx::query_scalar(
                "SELECT to_regclass('api_cloud_transcript_checkpoints') IS NOT NULL",
            )
            .fetch_one(&self.pool)
            .await?;
            if !ready {
                return Err(ApiError::unavailable("cloud_transcript_schema_not_ready"));
            }
        }
        Ok(())
    }

    /// Launch summaries contain no environment values, credentials or secret bindings.
    pub async fn launch_projects(&self, owner: &str) -> Result<Vec<Value>, ApiError> {
        let present: bool = crate::db::schema::present(&self.pool, "SELECT to_regclass('api_cloud_projects') IS NOT NULL AND to_regclass('api_cloud_project_builds') IS NOT NULL AND to_regclass('api_cloud_snapshots') IS NOT NULL").await?;
        if !present {
            return Ok(vec![]);
        }
        let rows = sqlx::query("SELECT to_jsonb(p) AS data, (SELECT jsonb_build_object('modelConfigurationVersion',b.settings->'rustLaunchModelConfigVersion','slackVersion',b.settings->'rustSlackVersion') FROM api_cloud_project_builds b WHERE b.account_id=p.account_id AND (b.settings->>'rustRuntimeCheckoutProjectId'=p.project_id OR b.settings->'rustRuntimeRepositoryLayouts' ? p.project_id) AND b.provider='boxd' AND b.state='ready' AND b.settings->>'runtimeRpcProtocol'='zuse-rpc-v1' AND b.settings->>'rustRuntimeStorageFormat'='zuse-rust-engine-v1' AND b.settings->>'rustSessionCommandVersion'='1' AND NOT EXISTS(SELECT 1 FROM api_cloud_snapshots s WHERE (s.provider=b.provider OR (b.provider='boxd' AND s.provider='box')) AND s.snapshot_id=b.snapshot_id AND s.state IN ('deleting','deleted')) ORDER BY b.updated_at DESC,b.build_id DESC LIMIT 1) AS runtime FROM api_cloud_projects p WHERE p.account_id=$1 AND p.included=true ORDER BY p.project_id").bind(owner).fetch_all(&self.pool).await?;
        // With a connection authority every new computer boots from a managed
        // base, and every managed base honours launch reasoning and model
        // options (`rustLaunchModelConfigVersion`), so no per-project build
        // has to attest it.
        let managed = self.connections.is_some();
        let mut managed_slack = false;
        if managed {
            for base in self
                .bases
                .read(&self.pool)
                .await?
                .iter()
                .filter(|base| base.provider == "boxd")
            {
                let release: crate::managed_bases::ManagedBaseRelease =
                    serde_json::from_value(base.record.clone())
                        .map_err(|_| ApiError::unavailable("managed_base_manifest_invalid"))?;
                release
                    .validate()
                    .map_err(|_| ApiError::unavailable("managed_base_manifest_invalid"))?;
                if release.manifest.rust_slack_version.unwrap_or(0)
                    >= if owner.starts_with("organization:") {
                        2
                    } else {
                        1
                    }
                    && (!owner.starts_with("organization:")
                        || release.manifest.rust_organization_execution_version == Some(1))
                {
                    managed_slack = true;
                }
            }
        }
        // `supportsSlack` means a Slack task can start on the project now.
        // Under a connection authority every project boots from a managed
        // base, so its `state` (only the legacy per-account image builds set
        // it to `ready`) does not matter; legacy launches need a ready
        // project and build. See `zuse_protocol::slack::project_ready`.
        Ok(rows.into_iter().map(|r| {
            let row: Value = r.get("data");
            let runtime: Option<Value> = r.get("runtime");
            let model_configuration = managed || runtime.as_ref().is_some_and(|value| value["modelConfigurationVersion"] == 1);
            json!({"projectId":row["project_id"],"repositoryIdentity":row["repository_identity"],"displayName":row["display_name"].as_str().or(row["repository_url"].as_str()).or(row["project_id"].as_str()),"repositoryUrl":row["repository_url"],"defaultBranch":row["default_branch"].as_str().unwrap_or("main"),"state":row["state"],"prepared":runtime.is_some()||managed_slack,"supportsSlack":managed_slack||(row["state"]=="ready"&&runtime.as_ref().is_some_and(|v|v["slackVersion"].as_u64().unwrap_or(0)>=if owner.starts_with("organization:"){2}else{1})),"supportsModelConfiguration":model_configuration,"providerId":"boxd"})
        }).collect())
    }

    /// Client visibility includes a pending Cloud checkout while it settles.
    pub async fn has_cloud_subscription(&self, owner: &str, now: i64) -> Result<bool, ApiError> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM api_entitlements
             WHERE account_id=$1 AND kind='cloud-workspace'
               AND (status='pending'
                    OR (status IN ('active','grace') AND (paid_through IS NULL OR paid_through>$2))
                    OR (status='ended' AND paid_through>$2)))",
        )
        .bind(owner)
        .bind(now)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn entitlements(&self, owner: &str) -> Result<Vec<Value>, ApiError> {
        let rows = sqlx::query("SELECT to_jsonb(e) AS data, (SELECT m.machine_id FROM api_machines m WHERE m.account_id=e.account_id AND m.entitlement_id=e.entitlement_id AND m.state <> 'destroyed' ORDER BY m.created_at DESC LIMIT 1) AS machine_id FROM api_entitlements e WHERE account_id=$1 ORDER BY created_at DESC, entitlement_id")
            .bind(owner).fetch_all(&self.pool).await?;
        rows.into_iter().map(|row| {
            let data: Value = row.try_get("data")?;
            let machine: Option<String> = row.try_get("machine_id")?;
            let mut public = json!({"entitlementId":data["entitlement_id"],"kind":data["kind"],"status":data["status"]});
            for (from, to) in [("offer_id", "offerId"), ("paid_through", "paidThrough"), ("credit_balance", "creditBalance")] {
                if !data[from].is_null() { public[to] = data[from].clone(); }
            }
            if let Some(machine) = machine { public["machineId"] = json!(machine); }
            Ok(public)
        }).collect()
    }

    pub async fn workspaces(
        &self,
        access: &Access,
        project: Option<&str>,
        knows_intern_rows: bool,
        which: computers::Which,
    ) -> Result<Vec<Value>, ApiError> {
        let mut rows = self
            .account_computers
            .rows(&self.pool, &access.owner_id, which)
            .await?;
        let now = chrono::Utc::now().timestamp_millis();
        rows.retain(|row| {
            project.is_none_or(|project| row["project_id"] == project)
                && (row["state"] != "deleted"
                    || row["deletion_tombstone_expires_at"]
                        .as_i64()
                        .is_some_and(|expires| expires > now))
        });
        // Chats the caller created plus chats shared with them, each with its badge.
        let mut visible = Vec::new();
        let mut sharing = Vec::new();
        for row in rows {
            // An Intern's computer belongs to its Intern (see `intern_computers`),
            // never to a chat list. Apps from before Intern computers can't
            // tell one from a chat, so no app is sent one here, asked or not.
            // A thread computer is listed (the Intern shows it) only to apps
            // that ask for chats only: older ones would list it as a chat.
            if Workspace::intern_computer(&row)
                || (!knows_intern_rows && Workspace::intern_thread(&row).is_some())
            {
                continue;
            }
            if let Some(badge) =
                crate::routes::chat_sharing::row_sharing(access, &row["request_config"])
            {
                visible.push(Workspace { row }.public());
                sharing.push(badge);
            }
        }
        crate::routes::chat_sharing::name_creators(
            self.workspace_directory.as_deref(),
            &mut sharing,
        )
        .await;
        let teammate_messages: std::collections::HashMap<String, i64> =
            if access.membership.is_some()
                && !visible.is_empty()
                && crate::db::schema::present(
                    &self.pool,
                    "SELECT to_regclass('zuse_rust_task_command_actions') IS NOT NULL",
                )
                .await?
            {
                let ids: Vec<_> = visible
                    .iter()
                    .filter_map(|row| row["workspaceId"].as_str())
                    .collect();
                sqlx::query_as::<_, (String, i64)>(
                    "SELECT workspace_id,max(created_at) FROM zuse_rust_task_command_actions
                     WHERE workspace_id=ANY($1) AND actor_id<>$2
                       AND acceptance->>'viewerWake'='true'
                     GROUP BY workspace_id",
                )
                .bind(ids)
                .bind(&access.actor.account_id)
                .fetch_all(&self.pool)
                .await?
                .into_iter()
                .collect()
            } else {
                Default::default()
            };
        for (public, (badge, _)) in visible.iter_mut().zip(sharing) {
            public["sharing"] = badge;
            if let Some(at) = public["workspaceId"]
                .as_str()
                .and_then(|id| teammate_messages.get(id))
            {
                public["lastTeammateMessageAt"] = json!(at);
            }
        }
        crate::runtime::messages::read::tell_turns(
            &self.pool,
            &self.account_computers.turns,
            &access.owner_id,
            &mut visible,
        )
        .await?;
        Ok(visible)
    }

    /// The Intern computers the caller may talk to: one per Intern, keyed by
    /// it, each with the launch that creates its Intern. A team's Interns
    /// are listed for every member; a personal Intern only for its owner.
    pub async fn intern_computers(&self, access: &Access) -> Result<Vec<Value>, ApiError> {
        let rows = self
            .account_computers
            .rows(&self.pool, &access.owner_id, computers::Which::Open)
            .await?;
        Ok(rows
            .into_iter()
            .filter(|row| row["state"] != "deleted")
            .filter_map(|row| intern_computer_entry(access, row))
            .collect())
    }

    /// The caller's computer for Intern `intern`, if it still has one.
    pub async fn intern_computer(
        &self,
        access: &Access,
        intern: &str,
    ) -> Result<Option<Value>, ApiError> {
        Ok(self
            .intern_computers(access)
            .await?
            .into_iter()
            .find(|entry| entry["zapperId"] == intern))
    }

    /// The computers running threads of Intern `intern`, whose own computer
    /// is `computer`: linked to it, or stamped with it when created (the
    /// link goes when its computer does; the stamp stays). Deleting the
    /// Intern deletes them, so none lingers as a chat or a machine. With no
    /// Intern computer left (`computer` is `None`) only the caller's own
    /// leftover threads are found: a teammate never deletes another's.
    pub async fn intern_thread_computers(
        &self,
        access: &Access,
        intern: &str,
        computer: Option<&str>,
    ) -> Result<Vec<String>, ApiError> {
        let linked = crate::db::schema::present(
            &self.pool,
            "SELECT to_regclass('zuse_rust_zapper_threads') IS NOT NULL",
        )
        .await?;
        let sql = format!(
            "SELECT workspace_id FROM api_cloud_workspaces WHERE account_id=$1 AND state NOT IN ('deleting','deleted') AND COALESCE(desired_state,'')<>'deleted' AND (COALESCE(request_config->'{legacy}'->>'zapperId',request_config->'{legacy}'->>'internId',request_config->'{field}'->>'zapperId',request_config->'{field}'->>'internId')=$2{linked}) AND ($3::text IS NOT NULL OR request_config->>'rustActorId'=$4) ORDER BY created_at, workspace_id",
            // Links are stored under the pre-rename key; read either name.
            legacy = zuse_protocol::interns::legacy::THREAD_FIELD,
            field = zuse_protocol::interns::THREAD_FIELD,
            linked = if linked {
                " OR workspace_id IN (SELECT child_workspace FROM zuse_rust_zapper_threads WHERE parent_workspace=$3 AND zapper_id=$2)"
            } else {
                ""
            },
        );
        Ok(sqlx::query_scalar(&sql)
            .bind(&access.owner_id)
            .bind(intern)
            .bind(computer)
            .bind(&access.actor.account_id)
            .fetch_all(&self.pool)
            .await?)
    }

    pub async fn workspace(&self, access: &Access, id: &str) -> Result<Workspace, ApiError> {
        let row = crate::db::chat_row::optional(
            &self.pool,
            id,
            Some(&access.owner_id),
            crate::db::chat_row::Lock::None,
        )
        .await?
        // A deleted chat answers until its tombstone expires.
        .filter(|row| {
            row["state"] != "deleted"
                || row["deletion_tombstone_expires_at"].as_i64().unwrap_or(0)
                    > chrono::Utc::now().timestamp_millis()
        })
        .ok_or_else(|| ApiError::not_found("cloud_workspace_not_found"))?;
        access.workspace_permission(&access.owner_id, &row["request_config"])?;
        Ok(Workspace { row })
    }

    pub async fn rename_workspace(
        &self,
        access: &Access,
        id: &str,
        title: &str,
    ) -> Result<Workspace, ApiError> {
        let mut tx = self.pool.begin().await?;
        let config: Option<Value> = sqlx::query_scalar(
            "SELECT request_config FROM api_cloud_workspaces
             WHERE account_id=$1 AND workspace_id=$2
               AND state NOT IN ('archiving','archived','deleting','deleted')
               AND desired_state NOT IN ('archived','deleted')
             FOR UPDATE",
        )
        .bind(&access.owner_id)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        let config = config.ok_or_else(|| ApiError::not_found("cloud_workspace_not_found"))?;
        if access.workspace_permission(&access.owner_id, &config)?
            != crate::access::Permission::Edit
        {
            return Err(ApiError::forbidden("cloud_workspace_edit_required"));
        }
        let row = sqlx::query_scalar(
            "UPDATE api_cloud_workspaces w
             SET request_config=jsonb_set(request_config,'{rustChatTitle}',to_jsonb($3::text)),
                 revision=revision+1
             WHERE account_id=$1 AND workspace_id=$2 RETURNING to_jsonb(w)",
        )
        .bind(&access.owner_id)
        .bind(id)
        .bind(title)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Workspace { row })
    }

    /// Read-only inspection: never claims ownership or advances a legacy job.
    pub async fn migration_report(&self) -> Result<Value, ApiError> {
        let read_only: bool =
            sqlx::query_scalar("SELECT current_setting('default_transaction_read_only') = 'on'")
                .fetch_one(&self.pool)
                .await?;
        let counts: Value = sqlx::query_scalar("SELECT jsonb_build_object('workspaces',count(*),'archived',count(*) FILTER (WHERE state='archived'),'deleted',count(*) FILTER (WHERE state='deleted'),'withRetainedMachine',count(*) FILTER (WHERE provider_sandbox_id IS NOT NULL),'withRecoveryArchive',count(*) FILTER (WHERE request_config ? 'recoveryArchive'),'withWrappedTranscriptKey',count(*) FILTER (WHERE wrapped_transcript_key IS NOT NULL),'withActiveLease',count(*) FILTER (WHERE lease_expires_at > (extract(epoch from now())*1000)::bigint)) FROM api_cloud_workspaces")
            .fetch_one(&self.pool).await?;
        let entitlements: i64 = sqlx::query_scalar("SELECT count(*) FROM api_entitlements")
            .fetch_one(&self.pool)
            .await?;
        Ok(
            json!({"mode":"read-only","referenceCommit":crate::REFERENCE_COMMIT,"githubReferenceCommit":crate::github::GITHUB_REFERENCE_COMMIT,
            "databaseReadOnly":read_only,"workspaces":counts,"entitlements":entitlements,"ownershipTransferred":false}),
        )
    }
}

/// A listed Intern computer, or `None` when the caller may not talk to it.
/// `owned` says whether the caller may manage it (change, link or delete
/// it): its owner, never a teammate.
pub(crate) fn intern_computer_entry(access: &Access, row: Value) -> Option<Value> {
    if row["account_id"].as_str() != Some(access.owner_id.as_str()) {
        return None;
    }
    let intern = Workspace::intern_id(&row)?.to_owned();
    let chat = crate::access::WorkspaceChat::from_row(&row).ok()?;
    chat.permission(access).ok()?;
    let owned = chat
        .authorize(access, crate::access::ChatOperation::ManageIntern)
        .is_ok();
    let launch = row["request_config"]
        .get(zuse_protocol::interns::LAUNCH_KEY)
        .or_else(|| row["request_config"].get(zuse_protocol::interns::legacy::LAUNCH_KEY))
        .cloned()
        .unwrap_or(Value::Null);
    let workspace = Workspace { row }.public();
    Some(json!({"zapperId": intern, "workspace": workspace, "launch": launch, "owned": owned}))
}

impl Workspace {
    /// An Intern's computer: it belongs to its Intern and is never a chat.
    pub(crate) fn intern_computer(row: &Value) -> bool {
        matches!(
            row["request_config"]["computerPurpose"].as_str(),
            Some(
                zuse_protocol::interns::COMPUTER_PURPOSE
                    | zuse_protocol::interns::legacy::COMPUTER_PURPOSE
            )
        ) || row["idempotency_key"]
            .as_str()
            .is_some_and(|key| key.starts_with("zapper:") || key.starts_with("intern:"))
    }
    /// The Intern owning this computer: its sealed launch names it, and
    /// computers from before the launch carried it keep it in their key.
    pub(crate) fn intern_id(row: &Value) -> Option<&str> {
        if !Self::intern_computer(row) {
            return None;
        }
        let launch = row["request_config"]
            .get(zuse_protocol::interns::LAUNCH_KEY)
            .or_else(|| row["request_config"].get(zuse_protocol::interns::legacy::LAUNCH_KEY));
        launch
            .and_then(|l| {
                l.get("zapperId")
                    .or_else(|| l.get("internId"))
                    .and_then(Value::as_str)
            })
            .or_else(|| {
                let key = row["idempotency_key"].as_str()?;
                key.strip_prefix("intern:")
                    .or_else(|| key.strip_prefix("zapper:"))
            })
            .filter(|id| !id.is_empty())
    }
    /// The Intern a thread computer works for, from the link stamped when
    /// it was created.
    pub(crate) fn intern_thread(
        row: &Value,
    ) -> Option<zuse_protocol::cloud_orchestration::InternThread> {
        Self::intern_thread_config(&row["request_config"])
    }
    /// [`Self::intern_thread`] from the computer's `request_config`.
    pub(crate) fn intern_thread_config(
        config: &Value,
    ) -> Option<zuse_protocol::cloud_orchestration::InternThread> {
        matches!(
            config[zuse_protocol::interns::COMPUTER_PURPOSE_FIELD].as_str(),
            Some(
                zuse_protocol::interns::THREAD_COMPUTER_PURPOSE
                    | zuse_protocol::interns::legacy::THREAD_COMPUTER_PURPOSE
            )
        )
        .then(|| zuse_protocol::interns::thread_link(config))
        .flatten()
    }
    pub fn public(&self) -> Value {
        let row = &self.row;
        let config = &row["request_config"];
        let mut out = json!({});
        if Self::intern_computer(row) {
            // Pre-rename names: apps of every version read them.
            use zuse_protocol::interns::{
                COMPUTER_PURPOSE_FIELD,
                legacy::{COMPUTER_INTERN_FIELD, COMPUTER_PURPOSE},
            };
            out[COMPUTER_PURPOSE_FIELD] = json!(COMPUTER_PURPOSE);
            if let Some(intern) = Self::intern_id(row) {
                out[COMPUTER_INTERN_FIELD] = json!(intern);
            }
        }
        // A computer running one of an Intern's threads lists with its link,
        // so apps show it under its Intern and never as a project chat.
        if let Some(link) = Self::intern_thread(row) {
            use zuse_protocol::interns::{
                COMPUTER_PURPOSE_FIELD,
                legacy::{THREAD_COMPUTER_PURPOSE, THREAD_FIELD},
            };
            out[COMPUTER_PURPOSE_FIELD] = json!(THREAD_COMPUTER_PURPOSE);
            out[THREAD_FIELD] = json!(link);
        }
        // Recovery may name the selected account, never a credential.
        if let Some(agent) = config["agent"]
            .as_str()
            .filter(|agent| matches!(*agent, "codex" | "claude" | "grok" | "antigravity" | "zuse"))
        {
            out["agent"] = json!(agent);
            // The account in use: the one picked since, else the launch one.
            if let Some(connection) = config["agentConnectionBindings"][agent]["connectionId"]
                .as_str()
                .or_else(|| config["agentConnectionId"].as_str())
                .filter(|id| !id.is_empty() && id.len() <= 512 && !id.chars().any(char::is_control))
            {
                out["agentConnectionId"] = json!(connection);
            }
        }
        if config["nativeModelProvider"]
            .as_str()
            .is_some_and(|p| matches!(p, "codex" | "grok"))
        {
            out["agent"] = json!("zuse");
        }
        // The model the chat launched on, so a closed chat's row can show
        // its model's maker (a credit or native model on Zuse's harness).
        if let Some(model) = config["model"]
            .as_str()
            .filter(|model| zuse_protocol::cloud_catalog::valid_model_id(model))
        {
            out["model"] = json!(model);
        }
        // A setup chat: the desktop marks its row.
        if crate::runtime::setup_workspace(row) {
            out[zuse_protocol::machine_setup::WORKSPACE_FIELD] = json!(true);
        }
        if crate::runtime::task_commands::command_mode(row) {
            out["commandDeliveryMode"] = json!(zuse_protocol::cloud_task_commands::MODE);
            out["commandAdmissionVersion"] = json!(zuse_protocol::cloud_task_commands::VERSION);
            out["taskCommandCanEdit"] = json!(false);
            out["queueRunSelectionVersion"] =
                json!(zuse_protocol::cloud_task_commands::QUEUE_RUN_SELECTION_VERSION);
            out[zuse_protocol::cloud_assets::MESSAGE_LIMIT_FIELD] =
                json!(zuse_protocol::cloud_assets::MAX_ASSETS);
        }
        for (from, to) in [
            ("workspace_id", "workspaceId"),
            ("project_id", "projectId"),
            ("build_id", "buildId"),
            ("provider", "providerId"),
            ("branch", "branch"),
            ("base_ref", "baseRef"),
            ("state", "state"),
            ("desired_state", "desiredState"),
            ("status_code", "statusCode"),
            ("runtime_state", "runtimeState"),
            ("revision", "revision"),
            ("chat_id", "chatId"),
            ("initial_session_id", "initialSessionId"),
            ("created_at", "createdAt"),
            ("updated_at", "updatedAt"),
            ("last_activity_at", "lastActivityAt"),
            ("deleted_at", "deletedAt"),
            (
                "deletion_tombstone_expires_at",
                "deletionTombstoneExpiresAt",
            ),
        ] {
            out[to] = row[from].clone();
        }
        // Why it slept, when the app explains it: a member's monthly limit,
        // or background work that stopped showing progress or ran past its
        // maximum (it no longer kept the computer awake).
        if matches!(row["state"].as_str(), Some("pausing" | "paused"))
            && let Some(reason) =
                config["rustLifecycleOperation"]["reason"]
                    .as_str()
                    .filter(|reason| {
                        matches!(
                            *reason,
                            "member-limit"
                                | crate::runtime::background_work::STALLED_REASON
                                | crate::runtime::background_work::LIMIT_REASON
                        )
                    })
        {
            out["pauseReason"] = json!(reason);
        }
        // How the computer last woke: from memory, or restarted from disk.
        let wake = &config["rustLastWake"];
        if wake["at"].is_i64() {
            out["lastWake"] = json!({"fromMemory":wake["fromMemory"].as_bool(),
                "at":wake["at"],"ms":wake["ms"].as_i64()});
        }
        if let Some(operation) = config.get("rustDeleteOperation") {
            out["deletion"] = json!({"operationId":operation["id"],"phase":operation["phase"]});
        }
        let ingress = &config["rustPreparationIngress"];
        out["runtimeIngressReady"] = json!(
            ingress["version"] == 1
                && ingress["operationId"] == config["rustAllocationOperationId"]
                && ingress["generation"] == config["runtimeGeneration"]
                && ingress["sourceMachineId"] == row["provider_sandbox_id"]
                && ingress["storageIncarnationId"]
                    == config["rustRuntimeStorage"]["storageIncarnationId"]
                && config["rustStorageEnrollment"]["phase"] == "committed"
                && row["desired_state"] == "ready"
                && matches!(row["state"].as_str(), Some("setup" | "ready"))
        );
        out["allocationRecovery"] = crate::runtime::allocation::rejection::metadata(row);
        let repair = crate::runtime::repair::workspace_metadata(row);
        out["computerRecreation"] =
            crate::runtime::recreation::workspace_metadata(row)["computerRecreation"].clone();
        out["computerRecreationAvailable"] = json!(false);
        out["runtimeRepairAvailable"] = repair["runtimeRepairAvailable"].clone();
        out["runtimeRepair"] = repair["runtimeRepair"].clone();
        let renamed_title = config["rustChatTitle"].as_str();
        out["title"] = json!(
            renamed_title
                .or_else(|| row["title"].as_str())
                .or_else(|| config["title"].as_str())
        );
        if let Some(title) = renamed_title {
            out["renamedTitle"] = json!(title);
        }
        if matches!(row["state"].as_str(), Some("archiving" | "archived"))
            || row["desired_state"] == "archived"
        {
            out["archiveStatus"] = json!(crate::archive::status(row));
        }
        out["imageGeneration"] = row["build_id"].clone();
        if config["rustPreparationVersion"] == 1 {
            let mut steps = json!({});
            for stage in ["repository", "environment", "credentials", "agent"] {
                let step = &config["preparation"][stage];
                // The agent step is only ever reported as a failure.
                let shown = match step["state"].as_str() {
                    Some("failed") => true,
                    Some("running" | "completed") => stage != "agent",
                    _ => false,
                };
                if shown {
                    let error = match step["errorCode"].as_str() {
                        Some("repository_preparation_failed") => {
                            Some("repository_preparation_failed")
                        }
                        Some("repository_network_unavailable") => {
                            Some("repository_network_unavailable")
                        }
                        Some("environment_setup_failed") => Some("environment_setup_failed"),
                        Some("credential_preparation_failed") => {
                            Some("credential_preparation_failed")
                        }
                        Some(zuse_protocol::cloud_computers::AGENT_START_FAILED) => {
                            Some(zuse_protocol::cloud_computers::AGENT_START_FAILED)
                        }
                        _ => None,
                    };
                    steps[stage] = json!({"state":step["state"],"errorCode":error,"startedAt":step["startedAt"].as_i64(),"updatedAt":step["updatedAt"].as_i64()});
                }
            }
            out["preparation"] = steps;
            if let Some(commit) = config["resolvedSourceCommit"]
                .as_str()
                .filter(|s| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                out["resolvedSourceCommit"] = json!(commit);
            }
        }
        out["rpcProtocol"] = json!(match config["runtimeRpcProtocol"].as_str() {
            Some(zuse_protocol::cloud_gateway::RUST_RPC) => zuse_protocol::cloud_gateway::RUST_RPC,
            None | Some(zuse_protocol::cloud_gateway::LEGACY_RPC) =>
                zuse_protocol::cloud_gateway::LEGACY_RPC,
            _ => "unsupported",
        });
        for key in ["codexAuthMode", "providerAuthMode"] {
            out[key] = json!(match config[key].as_str() {
                Some("broker-v1") => "broker-v1",
                Some("snapshot-native") => "snapshot-native",
                _ => "legacy-image",
            });
        }
        let mut timings = json!({});
        for key in [
            "requestedAt",
            "forkedAt",
            "resumeRequestedAt",
            "allocatedAt",
            "allocationDurationMs",
            "enrolledAt",
            "runtimeReadyAt",
            "enrollmentDurationMs",
            "networkOpenedAt",
            "credentialInstallDurationMs",
            "repositoryReadyAt",
            "repositoryDurationMs",
            "connectedAt",
            "connectionDurationMs",
            "durableChatCreatedAt",
            "chatCreateDurationMs",
            "agentStartedAt",
            "agentReadyAt",
            "messageAcceptedAt",
            "firstTurnStartedAt",
            "agentStartDurationMs",
            "launchDurationMs",
            "providerResumedAt",
            "providerResumeDurationMs",
        ] {
            if config["startupTimings"][key].is_number() {
                timings[key] = config["startupTimings"][key].clone();
            }
        }
        // Startup receipts describe past preparation. They cannot override a
        // current sleep/archive/delete transition or imply a retained agent
        // is already available while its computer is still waking.
        let phase = if matches!(
            row["state"].as_str(),
            Some("paused" | "pausing" | "archived" | "archiving" | "deleting" | "deleted")
        ) {
            match row["state"].as_str().unwrap_or_default() {
                "pausing" => "sleeping",
                state => state,
            }
        } else if row["state"] == "failed" {
            "failed"
        } else if row["status_code"] == "archive-restore-queued"
            || row["status_code"] == "archive-restoring"
        {
            if row["provider_sandbox_id"].is_string() {
                "booting"
            } else {
                "allocating"
            }
        } else if matches!(row["state"].as_str(), Some("queued" | "provisioning"))
            && row["desired_state"] == "ready"
            && config["rustLifecycleOperation"]["action"] == "resume"
            && matches!(
                config["rustLifecycleOperation"]["phase"].as_str(),
                Some("waking" | "launching")
            )
        {
            "resuming"
        } else if row["status_code"] == "agent-running"
            || (row["status_code"] == "ready" && row["runtime_state"] == "online")
            || timings["agentStartedAt"].is_number()
        {
            "running"
        } else if timings["repositoryReadyAt"].is_number() {
            "starting-agent"
        } else if row["runtime_state"] == "online" {
            "syncing-repository"
        } else if row["runtime_state"] == "connecting" {
            "authenticating-runtime"
        } else if row["provider_sandbox_id"].is_string() {
            "booting"
        } else {
            "allocating"
        };
        out["startupTimings"] = timings;
        out["startupPhase"] = json!(phase);
        if let Some(message) = config["startupFailureDiagnostic"]
            .as_str()
            .or_else(|| config["launchErrorCode"].as_str())
        {
            out["failureDiagnostic"] = json!(message);
        }
        out
    }
}

impl Store {
    pub fn with_phones(mut self, phones: Option<crate::phones::Phones>) -> Self {
        self.phones = phones.map(std::sync::Arc::new);
        self
    }
    pub fn phones(&self) -> Option<std::sync::Arc<crate::phones::Phones>> {
        self.phones.clone()
    }
    pub fn with_provider_connections(
        mut self,
        connections: Option<crate::provider_connections::ProviderConnections>,
    ) -> Self {
        self.provider_connections = connections.map(std::sync::Arc::new);
        self
    }
    pub fn with_staging_base_pin(
        mut self,
        pin: Option<std::sync::Arc<crate::managed_bases::candidate::StagingBasePin>>,
    ) -> Self {
        self.staging_candidate = pin;
        self
    }
    pub fn native_github(&self) -> Option<std::sync::Arc<crate::github::native::NativeGithub>> {
        self.github_native.clone()
    }
    pub fn with_native_github_from_env(
        mut self,
        write_pool: Option<PgPool>,
    ) -> anyhow::Result<Self> {
        let enabled =
            !crate::access_policy::Accounts::from_env("ZUSE_CLOUD_GITHUB_WRITE_ACCOUNTS")?
                .is_empty();
        let pool = if enabled {
            write_pool.ok_or_else(|| {
                anyhow::anyhow!("Standalone GitHub requires a writable authority pool")
            })?
        } else {
            self.pool.clone()
        };
        self.github_native = crate::github::native::NativeGithub::from_env(pool)?;
        Ok(self)
    }

    pub fn with_github_organization_authority(
        mut self,
        config: &crate::config::Config,
        write_pool: PgPool,
    ) -> anyhow::Result<Self> {
        if config.organizations_enabled && config.workos_api_key.is_some() {
            self.workspace_writer = Some(write_pool);

            self.workspace_directory = Some(std::sync::Arc::new(
                crate::github::native::organizations::WorkosDirectory::from_config(config)
                    .map_err(|e| anyhow::anyhow!("{}", e.code))?,
            ));
        }
        if config.organizations_enabled {
            if let Some(native) = &self.github_native {
                let directory =
                    crate::github::native::organizations::WorkosDirectory::from_config(config)
                        .map_err(|e| anyhow::anyhow!("{}", e.code))?;
                self.github_joining = Some(std::sync::Arc::new(
                    crate::github::native::organizations::Joining::new(
                        native.shared_pool(),
                        std::sync::Arc::new(directory),
                        std::sync::Arc::new(crate::github::native::organizations::GithubRoster(
                            native.clone(),
                        )),
                        native.accounts().clone(),
                    ),
                ));
            }
        }
        Ok(self)
    }
    pub fn github_organization_authority(
        &self,
    ) -> Option<std::sync::Arc<crate::github::native::organizations::Joining>> {
        self.github_joining.clone()
    }

    pub fn with_github_authority(mut self, github: crate::github::LegacyGithub) -> Self {
        self.github = Some(std::sync::Arc::new(github));
        self
    }
}

#[cfg(test)]
mod archive_projection_tests {
    use super::*;

    #[test]
    fn parallel_preparation_projection_exposes_safe_stage_facts_without_secrets() {
        let public = Workspace {
            row: json!({"request_config":{
                "rustPreparationVersion":1,
                "preparation":{
                    "repository":{"state":"running","startedAt":10,"updatedAt":10},
                    "credentials":{"state":"failed","errorCode":"credential_preparation_failed",
                        "startedAt":11,"updatedAt":20,"secret":"never-public"},
                    "agent":{"state":"completed","secret":"never-public"}
                }
            }}),
        }
        .public();
        assert_eq!(public["preparation"]["repository"]["state"], "running");
        assert_eq!(
            public["preparation"]["credentials"]["errorCode"],
            "credential_preparation_failed"
        );
        assert!(public["preparation"].get("agent").is_none());
        assert!(!public.to_string().contains("never-public"));
        assert_eq!(public["preparation"]["credentials"]["updatedAt"], 20);
        let failed = Workspace {
            row: json!({"request_config":{
                "rustPreparationVersion":1,
                "preparation":{"agent":{"state":"failed","errorCode":"agent_start_failed","secret":"never-public"}}
            }}),
        }
        .public();
        assert_eq!(public_agent_error(&failed), Some("agent_start_failed"));
        assert!(!failed.to_string().contains("never-public"));
    }

    #[test]
    fn public_rows_carry_the_launch_model() {
        let public = |model: Value| {
            Workspace {
                row: json!({"request_config":{"agent":"zuse","model":model}}),
            }
            .public()
        };
        assert_eq!(
            public(json!("managed/deepseek-v4-flash"))["model"],
            "managed/deepseek-v4-flash"
        );
        assert!(public(json!("bad model\n")).get("model").is_none());
        assert!(public(Value::Null).get("model").is_none());
    }

    fn public_agent_error(public: &Value) -> Option<&str> {
        public["preparation"]["agent"]["errorCode"].as_str()
    }
}
#[cfg(test)]
pub(crate) mod intern_computer_tests;
