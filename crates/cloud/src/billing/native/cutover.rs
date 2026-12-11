//! Explicit, atomic host ownership handoff. Native financial scopes remain untouched.
use super::*;
/// Host ownership tables a cutover re-keys by `account_id`. Only these
/// columns change; brokeboy_* financial scopes keep their original owner.
pub(crate) const CUTOVER_ACCOUNT_TABLES: &str = "SELECT table_name::text FROM information_schema.columns WHERE table_schema=current_schema() AND column_name='account_id' AND (table_name LIKE 'api_cloud_billing_%' OR table_name LIKE 'api_stripe_%' OR table_name LIKE 'zuse_brokeboy_%' OR table_name IN ('api_entitlements','api_cloud_workspaces','api_cloud_projects','api_cloud_project_builds','api_cloud_snapshots','api_cloud_snapshot_leases','api_cloud_workspace_launch_intents','api_cloud_github_installations','api_cloud_usage_outbox','api_cloud_workspace_usage','api_cloud_catalog_heads','api_cloud_catalog_changes')) ORDER BY table_name";
impl BillingControl {
    pub async fn cutover_workspace_billing(
        &self,
        source: &str,
        workspace: &str,
        membership: &str,
        key: &str,
        reason: &str,
        apply: bool,
        now: i64,
    ) -> Result<Value, ApiError> {
        if source.starts_with("organization:")
            || !workspace.starts_with("organization:")
            || source.is_empty()
            || membership.is_empty()
            || key.is_empty()
            || key.len() > 128
            || reason.trim().is_empty()
            || reason.len() > 1024
        {
            return Err(ApiError::bad_request("invalid_workspace_billing_cutover"));
        }
        let native = self
            .native
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("embedded_billing_disabled"))?;
        let mut tx = self.pool.begin().await?;
        let result = self
            .cutover_workspace_billing_in(
                &mut tx, source, workspace, membership, key, reason, apply, now,
            )
            .await?;
        tx.commit().await?;
        native.engine.refresh(&self.pool, workspace).await?;
        Ok(result)
    }

    /// Refresh the embedded billing view of `owner` after a cutover committed
    /// in a caller's transaction ([`Self::cutover_workspace_billing_in`]).
    pub(crate) async fn refresh_cutover_owner(&self, owner: &str) -> Result<(), ApiError> {
        if let Some(native) = &self.native {
            native.engine.refresh(&self.pool, owner).await?;
        }
        Ok(())
    }

    /// [`Self::cutover_workspace_billing`] inside the caller's transaction, so
    /// another ownership move commits or rolls back with it. The caller
    /// commits, then calls [`Self::refresh_cutover_owner`].
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn cutover_workspace_billing_in(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        source: &str,
        workspace: &str,
        membership: &str,
        key: &str,
        reason: &str,
        apply: bool,
        now: i64,
    ) -> Result<Value, ApiError> {
        if source.starts_with("organization:")
            || !workspace.starts_with("organization:")
            || source.is_empty()
            || membership.is_empty()
            || key.is_empty()
            || key.len() > 128
            || reason.trim().is_empty()
            || reason.len() > 1024
        {
            return Err(ApiError::bad_request("invalid_workspace_billing_cutover"));
        }
        let native = self
            .native
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("embedded_billing_disabled"))?;
        if !self.accounts.contains(source)
            || !self.accounts.contains(workspace)
            || !native.accounts.contains(source)
            || !native.accounts.contains(workspace)
        {
            return Err(ApiError::forbidden(
                "billing_cutover_writers_not_configured",
            ));
        }
        for owner in [source, workspace] {
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
                .bind(format!("cloud-create:{owner}"))
                .execute(&mut **tx)
                .await?;
        }
        let prior:Option<(String,String,String,String)>=sqlx::query_as("SELECT financial_owner,idempotency_key,creator_membership_id,reason FROM zuse_brokeboy_financial_bindings WHERE workspace_owner=$1").bind(workspace).fetch_optional(&mut **tx).await?;
        if let Some((owner, saved_key, saved_member, saved_reason)) = prior {
            if owner != source
                || saved_key != key
                || saved_member != membership
                || saved_reason != reason
            {
                return Err(ApiError::conflict("billing_cutover_identity_conflict"));
            }
            return Ok(
                json!({"duplicate":true,"workspaceOwner":workspace,"financialOwner":source}),
            );
        }
        let already_bound:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_brokeboy_financial_bindings WHERE financial_owner=$1 OR idempotency_key=$2)").bind(source).bind(key).fetch_one(&mut **tx).await?;
        if already_bound {
            return Err(ApiError::conflict("billing_cutover_identity_conflict"));
        }
        let owners:Vec<(String,String)>=sqlx::query_as("SELECT resource_id,backend FROM zuse_rust_control_owners WHERE resource_kind='billing' AND resource_id=ANY($1) ORDER BY resource_id FOR UPDATE").bind(vec![source,workspace]).fetch_all(&mut **tx).await?;
        if owners.len() != 2 || owners.iter().any(|(_, backend)| backend != "rust") {
            return Err(ApiError::conflict("billing_cutover_owner_not_rust"));
        }
        let state: Option<String> = sqlx::query_scalar(
            "SELECT state FROM zuse_brokeboy_accounts WHERE account_id=$1 FOR UPDATE",
        )
        .bind(source)
        .fetch_optional(&mut **tx)
        .await?;
        if state.as_deref() != Some("active") {
            return Err(ApiError::conflict("billing_cutover_source_not_enrolled"));
        }
        let existing:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_brokeboy_accounts WHERE account_id=$1) OR EXISTS(SELECT 1 FROM api_entitlements WHERE account_id=$1) OR EXISTS(SELECT 1 FROM api_stripe_customers WHERE account_id=$1) OR EXISTS(SELECT 1 FROM api_cloud_workspaces WHERE account_id=$1)").bind(workspace).fetch_one(&mut **tx).await?;
        if existing {
            return Err(ApiError::conflict("billing_cutover_destination_not_empty"));
        }
        let native_destination: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM brokeboy_customers WHERE id=$1)")
                .bind(workspace)
                .fetch_one(&mut **tx)
                .await?;
        if native_destination {
            return Err(ApiError::conflict("billing_cutover_destination_not_empty"));
        }
        let resources: Vec<Value> = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE account_id=$1 FOR UPDATE",
        )
        .bind(source)
        .fetch_all(&mut **tx)
        .await?;
        if resources
            .iter()
            .any(|r| !matches!(r["state"].as_str(), Some("paused" | "archived" | "deleted")))
        {
            return Err(ApiError::conflict(
                "billing_cutover_resources_must_be_stopped",
            ));
        }
        let jobs_pending:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_jobs WHERE state IN ('pending','running') AND resource_id IN (SELECT workspace_id FROM api_cloud_workspaces WHERE account_id=$1 UNION SELECT project_id FROM api_cloud_projects WHERE account_id=$1 UNION SELECT build_id FROM api_cloud_project_builds WHERE account_id=$1)) OR EXISTS(SELECT 1 FROM api_cloud_project_builds WHERE account_id=$1 AND state IN ('queued','building','sanitizing'))").bind(source).fetch_one(&mut **tx).await?;
        if jobs_pending {
            return Err(ApiError::conflict("billing_cutover_jobs_must_be_drained"));
        }
        let liabilities:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_cloud_billing_reservations WHERE account_id=$1 AND expires_at>$2) OR EXISTS(SELECT 1 FROM api_cloud_snapshot_leases WHERE account_id=$1 AND expires_at>$2) OR EXISTS(SELECT 1 FROM api_cloud_billing_outbox WHERE account_id=$1 AND acknowledged_at IS NULL) OR EXISTS(SELECT 1 FROM zuse_brokeboy_model_requests WHERE account_id=$1 AND state NOT IN ('settled','released','failed')) OR EXISTS(SELECT 1 FROM brokeboy_work WHERE scope IN ('test:c:'||$1,'live:c:'||$1) AND state<>'done') OR EXISTS(SELECT 1 FROM brokeboy_reservations WHERE scope IN ('test:c:'||$1,'live:c:'||$1) AND state NOT IN ('settled','released','expired'))").bind(source).bind(now).fetch_one(&mut **tx).await?;
        if liabilities {
            return Err(ApiError::conflict(
                "billing_cutover_reconciliation_required",
            ));
        }
        // Only host ownership columns change. Historical IDs, payloads, receipts and
        // all brokeboy_* tables are retained byte-for-byte under their original scope.
        let tables: Vec<String> = sqlx::query_scalar(CUTOVER_ACCOUNT_TABLES)
            .fetch_all(&mut **tx)
            .await?;
        let mut counts = serde_json::Map::new();
        for table in &tables {
            if !table.bytes().all(|c| c.is_ascii_lowercase() || c == b'_') {
                return Err(ApiError::unavailable("billing_cutover_schema_invalid"));
            }
            let count: i64 =
                sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table} WHERE account_id=$1"))
                    .bind(source)
                    .fetch_one(&mut **tx)
                    .await?;
            counts.insert(table.clone(), json!(count));
            let destination: i64 =
                sqlx::query_scalar(&format!("SELECT count(*) FROM {table} WHERE account_id=$1"))
                    .bind(workspace)
                    .fetch_one(&mut **tx)
                    .await?;
            if destination > 0 {
                return Err(ApiError::conflict("billing_cutover_destination_not_empty"));
            }
        }
        let resource_cutover = super::cutover_resources::ResourceCutover::prepare(
            tx,
            source,
            workspace,
            &resources,
            self.cutover_master.as_deref(),
            now,
        )
        .await?;
        let mut blockers = resource_cutover.blockers.clone();
        counts.extend(resource_cutover.counts.clone());
        let github_present: bool =
            sqlx::query_scalar("SELECT to_regclass('zuse_rust_github_installations') IS NOT NULL")
                .fetch_one(&mut **tx)
                .await?;
        let github_count: i64 = if github_present {
            sqlx::query_scalar(
                "SELECT count(*) FROM zuse_rust_github_installations WHERE owner_id=$1",
            )
            .bind(source)
            .fetch_one(&mut **tx)
            .await?
        } else {
            0
        };
        let mut github_proof = None;
        if github_count > 0 {
            if let Some((authority, access)) = &self.cutover_github {
                if access.owner_id != workspace
                    || access.actor.account_id != source
                    || access.membership.as_ref().map(|m| m.id.as_str()) != Some(membership)
                {
                    return Err(ApiError::forbidden("github_cutover_authority_required"));
                }
                match authority.prepare_workspace_cutover(source,access).await {
                    Ok(proof)=>github_proof=Some(proof),
                    Err(error)=>blockers.push(json!({"table":"zuse_rust_github_installations","rows":github_count,"code":error.code})),
                }
            }
        }
        let verified = github_proof
            .as_ref()
            .map(|proof| proof.installation_ids())
            .unwrap_or_default();
        let legacy_unverified:i64=sqlx::query_scalar("SELECT count(*) FROM api_cloud_github_installations WHERE account_id=$1 AND NOT(installation_id=ANY($2))").bind(source).bind(verified).fetch_one(&mut **tx).await?;
        if legacy_unverified > 0 {
            blockers.push(json!({"table":"api_cloud_github_installations","rows":legacy_unverified,"code":"billing_cutover_legacy_github_authority_required"}));
        }
        let ambiguous_creators = resources
            .iter()
            .filter(|r| {
                r["state"] != "deleted"
                    && r["request_config"]["rustActorId"].as_str() != Some(source)
            })
            .count();
        if ambiguous_creators > 0 {
            blockers.push(json!({"table":"api_cloud_workspaces","rows":ambiguous_creators,"code":"billing_cutover_creator_migration_required"}));
        }
        let legacy_resources = resources
            .iter()
            .filter(|r| {
                r["state"] != "deleted"
                    && r["request_config"]["rustOrganizationExecutionVersion"] != 1
            })
            .count();
        if legacy_resources > 0 {
            blockers.push(json!({"table":"api_cloud_workspaces","rows":legacy_resources,"code":"billing_cutover_runtime_upgrade_required"}));
        }
        for (table, column) in [
            ("zuse_rust_github_installations", "owner_id"),
            ("cloud_machine_images", "owner_id"),
            ("zuse_rust_project_cache_entries", "owner_id"),
            ("zuse_rust_project_cache_preparations", "owner_id"),
            ("zuse_rust_project_preparation_requests", "owner_id"),
            ("zuse_rust_project_cache_operations", "owner_id"),
            ("zuse_rust_project_source_bundles", "owner_id"),
        ] {
            if table == "zuse_rust_github_installations" && github_proof.is_some() {
                continue;
            }
            let present:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema=current_schema() AND table_name=$1 AND column_name=$2)").bind(table).bind(column).fetch_one(&mut **tx).await?;
            if present {
                let count: i64 =
                    sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table} WHERE {column}=$1"))
                        .bind(source)
                        .fetch_one(&mut **tx)
                        .await?;
                if count > 0 {
                    blockers.push(json!({"table":table,"rows":count,"code":"billing_cutover_authority_migration_required"}));
                }
            }
        }
        if apply && !blockers.is_empty() {
            return Err(ApiError::conflict(
                "billing_cutover_authority_migration_required",
            ));
        }
        if apply {
            sqlx::query("SET CONSTRAINTS ALL DEFERRED")
                .execute(&mut **tx)
                .await?;
            resource_cutover.apply(tx, source, workspace).await?;
            if let Some(proof) = github_proof {
                proof.apply(tx).await?;
            }
            for table in &tables {
                sqlx::query(&format!(
                    "UPDATE {table} SET account_id=$2 WHERE account_id=$1"
                ))
                .bind(source)
                .bind(workspace)
                .execute(&mut **tx)
                .await?;
            }
            sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{sharingPolicy}',jsonb_build_object('creatorSubject',$2::text,'creatorMembershipId',$3::text,'audience','private','permission','edit','grants','[]'::jsonb)),runtime_credential_hash=NULL,runtime_boot_token_hash=NULL,runtime_boot_token_expires_at=NULL WHERE account_id=$1").bind(workspace).bind(source).bind(membership).execute(&mut **tx).await?;
            sqlx::query("INSERT INTO zuse_brokeboy_financial_bindings(workspace_owner,financial_owner,creator_membership_id,idempotency_key,reason,created_at) VALUES($1,$2,$3,$4,$5,$6)").bind(workspace).bind(source).bind(membership).bind(key).bind(reason).bind(now).execute(&mut **tx).await?;
            // The old Rust writer cannot re-enroll or fall through to legacy.
            sqlx::query("UPDATE zuse_rust_control_owners SET backend='legacy',updated_at=$2 WHERE resource_kind='billing' AND resource_id=$1").bind(source).bind(now).execute(&mut **tx).await?;
        }
        Ok(
            json!({"preview":!apply,"workspaceOwner":workspace,"financialOwner":source,"rows":counts,"blockers":blockers,"nativeBalancesCopied":false,"externalCustomerRecreated":false}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The personal workspace migration moves billing through this cutover in
    /// its own transaction, so the payment customer and balance carry over.
    #[tokio::test]
    #[ignore = "requires explicit isolated localhost PostgreSQL"]
    async fn personal_migration_keeps_the_billing_customer() {
        use crate::personal_migration::tests as migration;
        let wakeups = include_str!("../../../migrations/0043_work_wakeups.sql");
        let notify = &wakeups[..wakeups.find("END $body$;").unwrap() + "END $body$;".len()];
        let schema: Vec<String> = [
            include_str!("../../../migrations/0000_application.sql"),
            include_str!("../../../migrations/0001_control_plane.sql"),
            include_str!("../../../migrations/0016_task_history.sql"),
            include_str!("../../../migrations/0019_workload_secrets.sql"),
            notify,
            include_str!("../../../migrations/0054_machine_minute_plans.sql"),
            MIGRATION,
            include_str!("../../../migrations/0033_shared_credits.sql"),
            include_str!("../../../migrations/0071_workspace_agreements.sql"),
            include_str!("../../../migrations/0073_workspace_financial_identity.sql"),
        ]
        .map(String::from)
        .to_vec();
        let mut fixture = migration::fixture("personal_billing", &schema).await;
        let pool = fixture.pool.clone();
        let source = "alice";
        // The fake directory names the first organization org-1.
        let workspace = "organization:org-1";
        sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('billing',$1,'rust',1,0)")
            .bind(source)
            .execute(&pool)
            .await
            .unwrap();
        let engine = Billing::open(
            DatabaseConnection {
                driver: Dialect::Postgres,
                url: fixture.url.clone(),
                max_connections: Some(4),
                acquire_timeout_ms: Some(3000),
            },
            BillingOptions::default(),
        )
        .await
        .unwrap();
        let provider: Arc<dyn PaymentProvider> = Arc::new(
            brokeboy::stripe::Stripe::new(brokeboy::stripe::StripeOptions::new(
                "sk_test_fixture".into(),
                "whsec_fixture".into(),
            ))
            .unwrap(),
        );
        let native = NativeBilling {
            engine: engine.clone().into(),
            environment: Environment::Test,
            provider,
            accounts: HashSet::from([source.into(), workspace.into()]),
            default_provider: "stripe".into(),
            return_origin: "https://fixture.invalid".into(),
            automatic_tax: false,
            portal_configuration: None,
            signer: None,
        };
        let control =
            BillingControl::from_pool(pool.clone(), vec![source.into(), workspace.into()])
                .with_native_billing(native);
        control
            .publish_native_catalog(
                json!({"features":[{"id":CREDIT_WALLET,"kind":"consumable"}],"plans":[]}),
                0,
            )
            .await
            .unwrap();
        control.enroll_native(source, false, 1000).await.unwrap();
        engine.call("credits.grant",json!({"customerId":source,"feature":CREDIT_WALLET,"amount":"7.5","origin":"purchase","sourceId":"personal-purchase","idempotencyKey":"personal-grant"})).await.unwrap();
        let before = engine
            .call(
                "credits.balance",
                json!({"customerId":source,"feature":CREDIT_WALLET}),
            )
            .await
            .unwrap();
        fixture.state.store = fixture.state.store.clone().with_billing_control(control);

        let dry = crate::personal_migration::migrate(
            &fixture.state,
            &migration::actor(source),
            migration::request(true),
        )
        .await
        .unwrap();
        assert_eq!(dry["billingCutover"], true);
        assert_eq!(dry["blockers"], json!([]));
        let moved = crate::personal_migration::migrate(
            &fixture.state,
            &migration::actor(source),
            migration::request(false),
        )
        .await
        .unwrap();
        assert_eq!(moved["workspace"]["id"], "org-1");
        let binding: (String, String) = sqlx::query_as(
            "SELECT workspace_owner,financial_owner FROM zuse_brokeboy_financial_bindings",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(binding, (workspace.into(), source.into()));
        let customers: i64 = sqlx::query_scalar("SELECT count(*) FROM brokeboy_customers")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(customers, 1, "the payment customer is kept, not recreated");
        let control = fixture.state.store.billing.clone().unwrap();
        let native = control.native_for(workspace).await.unwrap().unwrap();
        let after = native
            .engine
            .call(
                "credits.balance",
                json!({"customerId":workspace,"feature":CREDIT_WALLET}),
            )
            .await
            .unwrap();
        assert_eq!(before["available"], after["available"]);
        assert_eq!(
            control.financial_host_owner(source).await.unwrap(),
            workspace
        );
        // Billing moved by cutover is rolled back by the operator procedure.
        assert_eq!(
            crate::personal_migration::reverse(&pool, None, source, "rehearsal", true)
                .await
                .unwrap_err()
                .code,
            "personal_migration_reverse_requires_operator_cutover"
        );
        control.close_native_billing().await.unwrap();
        fixture.finish().await;
    }
    #[tokio::test]
    #[ignore = "requires explicit isolated localhost PostgreSQL"]
    async fn financial_cutover_keeps_one_wallet_and_rejects_old_writer() {
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("localhost" | "127.0.0.1")
        ));
        let admin = PgPool::connect(&url).await.unwrap();
        let schema = format!("cutover_{}", uuid::Uuid::new_v4().simple());
        sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let mut scoped = reqwest::Url::parse(&url).unwrap();
        scoped
            .query_pairs_mut()
            .append_pair("options", &format!("-csearch_path={schema}"));
        let pool = PgPool::connect(scoped.as_str()).await.unwrap();
        let wakeups = include_str!("../../../migrations/0043_work_wakeups.sql");
        let notify = &wakeups[..wakeups.find("END $body$;").unwrap() + "END $body$;".len()];
        for sql in [
            include_str!("../../../migrations/0000_application.sql"),
            include_str!("../../../migrations/0001_control_plane.sql"),
            include_str!("../../../migrations/0016_task_history.sql"),
            include_str!("../../../migrations/0019_workload_secrets.sql"),
            notify,
            include_str!("../../../migrations/0054_machine_minute_plans.sql"),
            MIGRATION,
            // Historical: 0057 alters a table that 0033 created.
            include_str!("../../../migrations/0033_shared_credits.sql"),
            include_str!("../../../migrations/0071_workspace_agreements.sql"),
            include_str!("../../../migrations/0073_workspace_financial_identity.sql"),
        ] {
            sqlx::raw_sql(sql).execute(&pool).await.unwrap();
        }
        let source = "original-user";
        let workspace = "organization:team";
        sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('billing',$1,'rust',1,0),('billing',$2,'rust',1,0)").bind(source).bind(workspace).execute(&pool).await.unwrap();
        let engine = Billing::open(
            DatabaseConnection {
                driver: Dialect::Postgres,
                url: scoped.to_string(),
                max_connections: Some(4),
                acquire_timeout_ms: Some(3000),
            },
            BillingOptions::default(),
        )
        .await
        .unwrap();
        let provider: Arc<dyn PaymentProvider> = Arc::new(
            brokeboy::stripe::Stripe::new(brokeboy::stripe::StripeOptions::new(
                "sk_test_fixture".into(),
                "whsec_fixture".into(),
            ))
            .unwrap(),
        );
        let native = NativeBilling {
            engine: engine.clone().into(),
            environment: Environment::Test,
            provider,
            accounts: HashSet::from([source.into(), workspace.into()]),
            default_provider: "stripe".into(),
            return_origin: "https://fixture.invalid".into(),
            automatic_tax: false,
            portal_configuration: None,
            signer: None,
        };
        let mut control =
            BillingControl::from_pool(pool.clone(), vec![source.into(), workspace.into()])
                .with_native_billing(native);
        control
            .publish_native_catalog(
                json!({"features":[{"id":CREDIT_WALLET,"kind":"consumable"}],"plans":[]}),
                0,
            )
            .await
            .unwrap();
        control.enroll_native(source, false, 1000).await.unwrap();
        engine.call("credits.grant",json!({"customerId":source,"feature":CREDIT_WALLET,"amount":"12.5","origin":"purchase","sourceId":"original-purchase","idempotencyKey":"original-grant"})).await.unwrap();
        let before = engine
            .call(
                "credits.balance",
                json!({"customerId":source,"feature":CREDIT_WALLET}),
            )
            .await
            .unwrap();
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        let encoded = URL_SAFE_NO_PAD.encode([87; 32]);
        let master = crate::crypto::MasterKey::parse(&encoded).unwrap();
        let (original_key, wrapped) = master.create_transcript_key(source, "machine").unwrap();
        let history = master
            .seal_api(
                "task-history:original-user:machine:session:1",
                "private transcript message",
            )
            .unwrap();
        let secret = master
            .seal_api(
                "workload-secret:original-user:project:secret:1",
                "project-secret-value",
            )
            .unwrap();
        sqlx::query("INSERT INTO api_cloud_projects(project_id,account_id,repository_identity,repository_url,display_name,default_branch,visibility,git_connection_kind,configuration_digest,state,idempotency_key,created_at,updated_at) VALUES('project',$1,'repo','https://github.com/example/repo','Project','main','private','public','digest','ready','project',0,0)").bind(source).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO api_cloud_project_builds(build_id,project_id,account_id,provider,template_version,configuration_digest,state,idempotency_key,next_action_at,created_at,updated_at) VALUES('build','project',$1,'boxd','fixture','digest','ready','build',0,0,0)").bind(source).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO api_cloud_workspaces(workspace_id,account_id,project_id,build_id,provider,chat_id,initial_session_id,branch,base_ref,state,desired_state,status_code,wrapped_transcript_key,idempotency_key,request_config,next_action_at,created_at,updated_at,last_activity_at,runtime_credential_hash) VALUES('machine',$1,'project','build','boxd','chat','session','main','main','paused','paused','paused',$2,'machine',$3,0,0,0,0,'old-runtime-authority')").bind(source).bind(&wrapped).bind(json!({"rustActorId":source,"rustOrganizationExecutionVersion":1})).execute(&pool).await.unwrap();
        let session_cipher = master
            .seal_api(
                "task-history:original-user:machine:session:metadata",
                "private session metadata",
            )
            .unwrap();
        sqlx::query("INSERT INTO zuse_rust_task_history_sessions VALUES('machine','session',1,'epoch',1,1,$1,0)").bind(session_cipher).execute(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO zuse_rust_task_history_messages VALUES('machine','session',1,'cursor',$1)",
        )
        .bind(history)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO zuse_rust_workload_secrets VALUES('secret',$1,'project','PROJECT_SECRET',1,$2,NULL,0,0)").bind(source).bind(secret).execute(&pool).await.unwrap();
        let missing_key = control
            .cutover_workspace_billing(
                source,
                workspace,
                "membership-one",
                "handoff-one",
                "explicit workspace adoption",
                false,
                2000,
            )
            .await
            .unwrap();
        assert!(
            missing_key["blockers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|b| b["code"] == "billing_cutover_data_key_required")
        );
        control =
            control.with_workspace_cutover_key(crate::crypto::MasterKey::parse(&encoded).unwrap());
        // An object-backed record needs object-store authority. Even with the
        // valid key, the entire ownership/financial handoff must remain atomic.
        sqlx::query("INSERT INTO zuse_rust_tool_output_refs VALUES('machine','blob','session')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO zuse_rust_tool_output_chunks VALUES('machine','blob',0,1,1,'fingerprint',NULL,'external-object',true)").execute(&pool).await.unwrap();
        assert!(
            control
                .cutover_workspace_billing(
                    source,
                    workspace,
                    "membership-one",
                    "handoff-one",
                    "explicit workspace adoption",
                    true,
                    2000
                )
                .await
                .is_err()
        );
        let unchanged:(String,String)=sqlx::query_as("SELECT account_id,wrapped_transcript_key FROM api_cloud_workspaces WHERE workspace_id='machine'").fetch_one(&pool).await.unwrap();
        assert_eq!(unchanged, (source.into(), wrapped));
        sqlx::query("DELETE FROM zuse_rust_tool_output_chunks")
            .execute(&pool)
            .await
            .unwrap();
        let preview = control
            .cutover_workspace_billing(
                source,
                workspace,
                "membership-one",
                "handoff-one",
                "explicit workspace adoption",
                false,
                2000,
            )
            .await
            .unwrap();
        assert_eq!(preview["preview"], true);
        assert_eq!(preview["blockers"], json!([]));
        control
            .cutover_workspace_billing(
                source,
                workspace,
                "membership-one",
                "handoff-one",
                "explicit workspace adoption",
                true,
                2000,
            )
            .await
            .unwrap();
        let duplicate = control
            .cutover_workspace_billing(
                source,
                workspace,
                "membership-one",
                "handoff-one",
                "explicit workspace adoption",
                true,
                2000,
            )
            .await
            .unwrap();
        assert_eq!(duplicate["duplicate"], true);
        let native = control.native_for(workspace).await.unwrap().unwrap();
        let after = native
            .engine
            .call(
                "credits.balance",
                json!({"customerId":workspace,"feature":CREDIT_WALLET}),
            )
            .await
            .unwrap();
        assert_eq!(before["available"], after["available"]);
        assert_eq!(
            control.native_for(source).await.err().unwrap().code,
            "billing_workspace_migration_required"
        );
        assert_eq!(
            control.financial_host_owner(source).await.unwrap(),
            workspace
        );
        let customers: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM brokeboy_customers")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(customers, 1);
        // Simulate restarting the application adapter: the core financial
        // database survives, while its per-process logical-owner cache is empty.
        // A fully drained account has no model request to populate that cache.
        let cold_native = NativeBilling {
            engine: engine.clone().into(),
            environment: Environment::Test,
            provider: native.provider.clone(),
            accounts: HashSet::from([source.into(), workspace.into()]),
            default_provider: "stripe".into(),
            return_origin: "https://fixture.invalid".into(),
            automatic_tax: false,
            portal_configuration: None,
            signer: None,
        };
        assert!(
            cold_native
                .engine
                .call(
                    "credits.balance",
                    json!({"customerId":workspace,"feature":CREDIT_WALLET})
                )
                .await
                .is_err(),
            "fixture must start without a cached logical-owner mapping"
        );
        let cold_control =
            BillingControl::from_pool(pool.clone(), vec![source.into(), workspace.into()])
                .with_native_billing(cold_native);
        let maintenance = cold_control.native_maintenance().await.unwrap();
        assert_eq!(maintenance["reports"].as_array().unwrap().len(), 1);
        let cold_balance = cold_control
            .native
            .as_ref()
            .unwrap()
            .engine
            .call(
                "credits.balance",
                json!({"customerId":workspace,"feature":CREDIT_WALLET}),
            )
            .await
            .unwrap();
        assert_eq!(cold_balance["available"], before["available"]);
        let customers: i64 = sqlx::query_scalar("SELECT count(*) FROM brokeboy_customers")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            customers, 1,
            "cold maintenance must not create a second wallet owner"
        );
        let wrapped: String = sqlx::query_scalar(
            "SELECT wrapped_transcript_key FROM api_cloud_workspaces WHERE workspace_id='machine'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            *master
                .open_transcript_key(workspace, "machine", &wrapped)
                .unwrap(),
            *original_key
        );
        assert!(
            master
                .open_transcript_key(source, "machine", &wrapped)
                .is_err()
        );
        let history: String =
            sqlx::query_scalar("SELECT ciphertext FROM zuse_rust_task_history_messages")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            &*master
                .open_api("task-history:organization:team:machine:session:1", &history)
                .unwrap(),
            b"private transcript message"
        );
        let (owner, secret): (String, String) =
            sqlx::query_as("SELECT owner_id,ciphertext FROM zuse_rust_workload_secrets")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(owner, workspace);
        assert_eq!(
            &*master
                .open_api(
                    "workload-secret:organization:team:project:secret:1",
                    &secret
                )
                .unwrap(),
            b"project-secret-value"
        );
        let credential: Option<String> = sqlx::query_scalar(
            "SELECT runtime_credential_hash FROM api_cloud_workspaces WHERE workspace_id='machine'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(credential.is_none());
        control.close_native_billing().await.unwrap();
        pool.close().await;
        sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
        admin.close().await;
    }
}
