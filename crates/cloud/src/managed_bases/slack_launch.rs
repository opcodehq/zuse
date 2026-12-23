//! A Slack request launches a chat the way the desktop does: server-admitted,
//! started alongside its checkout, named for the request, with the request
//! as its first turn, labelled as Slack only on runtimes that read it.
use super::tests::release;
use super::*;
use crate::{
    access::{Access, Scope},
    auth::Principal,
    crypto::MasterKey,
    runtime::RuntimeControl,
    tickets::TicketSigner,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use std::sync::Arc;
use zuse_protocol::slack::MessageSource;

const RUNTIME: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_slack_request_launches_a_server_admitted_chat_like_the_desktop() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated PostgreSQL required");
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1" | "localhost" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let _staging = crate::STAGING_SCHEMA_LOCK.lock().await;
    crate::reset_staging_test_schema(&admin).await;
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(5)
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::query("SET search_path=zuse_staging")
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    for migration in [
        include_str!("../../migrations/0000_application.sql"),
        include_str!("../../migrations/0001_control_plane.sql"),
        include_str!("../../migrations/0002_gateway_leases.sql"),
        include_str!("../../migrations/0003_command_mailbox.sql"),
        include_str!("../../migrations/0004_allocations.sql"),
        include_str!("../../migrations/0005_lifecycle.sql"),
        include_str!("../../migrations/0006_recovery.sql"),
        include_str!("../../migrations/0007_images.sql"),
        include_str!("../../migrations/0007_restore.sql"),
        include_str!("../../migrations/0008_delete.sql"),
        include_str!("../../migrations/0008_launch_assets.sql"),
        include_str!("../../migrations/0009_computers.sql"),
        include_str!("../../migrations/0089_member_agent_connections.sql"),
        include_str!("../../migrations/0010_managed_bases.sql"),
        include_str!("../../migrations/0011_transcript_heads.sql"),
        include_str!("../../migrations/0012_provider_receipts.sql"),
        include_str!("../../migrations/0013_recovery_receipts.sql"),
        include_str!("../../migrations/0014_restore_receipts.sql"),
        include_str!("../../migrations/0015_github.sql"),
        include_str!("../../migrations/0016_task_history.sql"),
        include_str!("../../migrations/0017_account_events.sql"),
        include_str!("../../migrations/0019_workload_secrets.sql"),
        include_str!("../../migrations/0020_staging_managed_base_candidates.sql"),
        include_str!("../../migrations/0021_runtime_repairs.sql"),
        include_str!("../../migrations/0023_managed_base_admission_lock.sql"),
        include_str!("../../migrations/0025_admission_read_batch.sql"),
        include_str!("../../migrations/0026_task_command_admission.sql"),
        crate::runtime::messages::MIGRATION,
        include_str!("../../migrations/0031_machine_images.sql"),
        include_str!("../../migrations/0034_runtime_releases.sql"),
    ] {
        sqlx::raw_sql(migration).execute(&pool).await.unwrap();
    }
    let now = chrono::Utc::now().timestamp_millis();
    sqlx::query("INSERT INTO api_entitlements(entitlement_id,account_id,kind,provider,status,paid_through,created_at,updated_at) VALUES('ent','user-test','cloud-workspace','polar','active',$1,$2,$2)").bind(now+86400000).bind(now).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO api_cloud_billing_periods(period_id,account_id,status,period_start,period_end,base_price_micros,included_provider_cost_micros,markup_basis_points,price_catalog_version,overage_cap_micros,created_at,updated_at) VALUES('period','user-test','manual',$1,$2,0,5000000,0,'fixture',0,$1,$1)").bind(now-1000).bind(now+86400000).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO api_cloud_projects(project_id,account_id,repository_identity,repository_url,display_name,default_branch,visibility,git_connection_kind,configuration_digest,state,idempotency_key,created_at,updated_at) VALUES('project','user-test','github.com/example/repo','https://github.com/example/repo.git','repo','main','public','github-app','fixture','connected','project-key',$1,$1)").bind(now).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO cloud_agent_connections(connection_id,owner_id,idempotency_key,request_digest,agent,method,state,created_at,updated_at) VALUES('connection','user-test','auth-key','fixture','codex','api-key','connected',$1,$1)").bind(now).execute(&pool).await.unwrap();
    // A base whose runtime takes server-admitted commands, as certified.
    let mut base = json!(release());
    base["manifest"]["rustCommandAdmissionVersion"] = json!(2);
    base["manifest"]["rustSlackVersion"] = json!(1);
    base["manifest"]["rustGithubCredentialsVersion"] = json!(1);
    base["manifest"]["githubCli"] = json!({"version":"gh version 2.80.0","sha256":"a".repeat(64),"wrapperSha256":"b".repeat(64),"loginShellResolvedManaged":true});
    base["manifest"]["rustGithubCliVersion"] = json!(1);
    base["manifest"]["commandAdmission"] = json!({"version":1,"runtimeSha256":RUNTIME,"commandAdmissionVersion":2,"runtimeRpcProtocol":"zuse-rpc-v1","storageFormat":zuse_protocol::cloud::RUST_RUNTIME_STORAGE_FORMAT,"sessionCommandVersion":1,"executionProgressVersion":1});
    let base: ManagedBaseRelease = serde_json::from_value(base).unwrap();
    base.register(&pool, now).await.unwrap();
    let advertise = |capabilities: Value| {
        let pool = pool.clone();
        async move {
            sqlx::query("INSERT INTO zuse_rust_runtime_releases(sha256,version,architecture,storage_formats,capabilities,bootstrap_capabilities,signature,artifact_key,compressed_size_bytes,state,created_at,updated_at) VALUES($1,'fixture','x86_64','[]','{}',$2,'signature','runtime/fixture',1,'stable',0,0) ON CONFLICT(sha256) DO UPDATE SET bootstrap_capabilities=EXCLUDED.bootstrap_capabilities")
                .bind(RUNTIME)
                .bind(capabilities)
                .execute(&pool)
                .await
                .unwrap();
        }
    };
    advertise(json!([
        zuse_protocol::cloud_task_commands::SLACK_SESSION_SOURCE_CAPABILITY
    ]))
    .await;

    let key = URL_SAFE_NO_PAD.encode([58; 32]);
    let signing = ed25519_dalek::SigningKey::from_bytes(&[59; 32]);
    let jwk = json!({"kty":"OKP","crv":"Ed25519","d":URL_SAFE_NO_PAD.encode([59;32]),"x":URL_SAFE_NO_PAD.encode(signing.verifying_key().as_bytes())});
    let authority = Arc::new(crate::connections::ConnectionControl::from_pool(
        pool.clone(),
        MasterKey::parse(&key).unwrap(),
        vec!["user-test".into()],
    ));
    let control = RuntimeControl::from_pool(
        pool.clone(),
        MasterKey::parse(&key).unwrap(),
        TicketSigner::from_jwk(&jwk.to_string(), "https://api.example.test").unwrap(),
    )
    .with_creation_accounts(vec!["user-test".into()])
    .with_fast_start_accounts(vec!["user-test".into()])
    .with_credential_authority(authority.clone())
    .with_task_command_creation(true);
    let github =
        crate::github::native::admission_fixture::connected(&pool, "user-test", "user-test").await;
    control
        .configure_scope_authority(
            Arc::new(crate::github::native::admission_fixture::PersonalIdentity),
            Some(github.github.clone()),
            false,
        )
        .unwrap();
    let mut store = crate::store::Store::from_pool(pool.clone());
    store.connections = Some(authority);
    let access = Access {
        actor: Principal {
            account_id: "user-test".into(),
        },
        scope: Scope::Personal,
        owner_id: "user-test".into(),
        membership: None,
    };
    // Slack asks the same question the desktop's launch context answers.
    assert!(
        control
            .launches_server_admitted(&store, &access, "boxd", now)
            .await
            .unwrap()
    );

    let source = MessageSource::Slack {
        text: "Why do deploys fail on Fridays?".into(),
        author: Some("Ada Lovelace".into()),
        channel: Some("engineering".into()),
    };
    let request = |key: &str, branch: &str| -> crate::runtime::creation::CreateWorkspace {
        serde_json::from_value(json!({"projectId":"project","providerId":"boxd","baseRef":"cccccccccccccccccccccccccccccccccccccccc","branch":branch,"agent":"codex","model":"fixture","agentConnectionId":"connection","runtimeMode":"auto","idempotencyKey":key,"initialMessageDelivery":zuse_protocol::cloud_task_commands::MODE,"firstMessage":"Request from Slack (thread 1, from Ada Lovelace in #engineering):\n\nWhy do deploys fail on Fridays?"})).unwrap()
    };
    let launch = |id: &str| {
        let pool = pool.clone();
        let id = id.to_owned();
        async move {
            let (config, envelope): (Value, Value) = sqlx::query_as("SELECT w.request_config,c.envelope FROM api_cloud_workspaces w JOIN zuse_rust_mailbox_commands c ON c.workspace_id=w.workspace_id AND c.command_id='launch:'||w.workspace_id WHERE w.workspace_id=$1")
                .bind(&id)
                .fetch_one(&pool)
                .await
                .unwrap();
            (config, envelope)
        }
    };

    let (created, _) = control
        .create_slack_workspace(
            &access,
            request("slack-thread:a", "task/slack-a"),
            Some(&source),
            now,
        )
        .await
        .unwrap();
    assert_eq!(
        created["initialMessageDelivery"],
        zuse_protocol::cloud_task_commands::MODE,
        "the desktop can send this chat follow-ups"
    );
    let id = created["workspace"]["workspaceId"].as_str().unwrap();
    let (config, envelope) = launch(id).await;
    assert_eq!(
        config["title"], "Why do deploys fail on Fridays?",
        "named for the request as its sender wrote it"
    );
    assert_eq!(
        config["rustFastStartVersion"], 1,
        "the agent starts alongside the checkout, as for desktop chats"
    );
    assert_eq!(
        envelope["actor"]["kind"],
        zuse_protocol::cloud_commands::CommandActor::SLACK_KIND,
        "the request is the chat's first turn, sent as Slack"
    );
    let envelope: zuse_protocol::cloud_commands::CommandEnvelope =
        serde_json::from_value(envelope).unwrap();
    let transcript: String = sqlx::query_scalar(
        "SELECT wrapped_transcript_key FROM api_cloud_workspaces WHERE workspace_id=$1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let raw = MasterKey::parse(&key)
        .unwrap()
        .open_transcript_key("user-test", id, &transcript)
        .unwrap();
    let opened = zuse_cloud_runtime::mailbox::CommandKey::parse(&raw)
        .unwrap()
        .decrypt(&envelope)
        .unwrap();
    let command: zuse_protocol::cloud_commands::CloudSessionCommand =
        serde_json::from_slice(&opened).unwrap();
    assert_eq!(command.source.as_ref(), Some(&source));

    // A base runtime that can't read Slack session commands gets the member.
    advertise(json!([])).await;
    let (older, _) = control
        .create_slack_workspace(
            &access,
            request("slack-thread:b", "task/slack-b"),
            Some(&source),
            now,
        )
        .await
        .unwrap();
    let (_, envelope) = launch(older["workspace"]["workspaceId"].as_str().unwrap()).await;
    assert!(
        envelope["actor"].get("kind").is_none(),
        "an older runtime gets the member, never a Slack actor it refuses"
    );

    // A client can't label its own launch as Slack: only Slack's path names one.
    let (desktop, _) = control
        .create_workspace(&access, request("desktop", "task/desktop"), now)
        .await
        .unwrap();
    let (config, envelope) = launch(desktop["workspace"]["workspaceId"].as_str().unwrap()).await;
    assert!(envelope["actor"].get("kind").is_none());
    assert_eq!(
        config["title"],
        "Request from Slack (thread 1, from Ada Lovelace in #engineering):"
    );

    // Whatever a request asks for, the server takes its computer's messages.
    let unasked = |key: &str, branch: &str| {
        let mut body = serde_json::to_value(request(key, branch)).unwrap();
        body.as_object_mut().unwrap().remove("initialMessageDelivery");
        serde_json::from_value::<crate::runtime::creation::CreateWorkspace>(body).unwrap()
    };
    let (plain, _) = control
        .create_workspace(&access, unasked("unasked", "task/unasked"), now)
        .await
        .unwrap();
    let (chat, _) = control
        .create_slack_workspace(
            &access,
            unasked("slack-thread:unasked", "task/slack-unasked"),
            Some(&source),
            now,
        )
        .await
        .unwrap();
    for created in [plain, chat] {
        assert_eq!(
            created["initialMessageDelivery"],
            zuse_protocol::cloud_task_commands::MODE
        );
        let id = created["workspace"]["workspaceId"].as_str().unwrap();
        let (config, _) = launch(id).await;
        assert_eq!(
            [
                &config["commandDeliveryMode"],
                &config["rustCommandAdmissionVersion"],
                &config["rustCommandMailboxEnabled"],
                &config["runtimeRpcProtocol"],
            ],
            [
                &json!(zuse_protocol::cloud_task_commands::MODE),
                &json!(zuse_protocol::cloud_task_commands::VERSION),
                &json!(true),
                &json!(zuse_protocol::cloud_gateway::RUST_RPC),
            ]
        );
        let sealed: i64 = sqlx::query_scalar("SELECT (SELECT count(*) FROM zuse_rust_task_command_policies WHERE workspace_id=$1)+(SELECT count(*) FROM zuse_rust_task_command_sessions WHERE workspace_id=$1)")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(sealed, 2, "its policy and its conversation");
    }
    // No request can ask for a computer an app seals commands for.
    let mut sealed_by_app = serde_json::to_value(request("by-app", "task/by-app")).unwrap();
    sealed_by_app["initialMessageDelivery"] = json!("mailbox-v1");
    assert_eq!(
        control
            .create_workspace(&access, serde_json::from_value(sealed_by_app).unwrap(), now)
            .await
            .unwrap_err()
            .code,
        "invalid_initial_message_delivery"
    );
    let older: i64 = sqlx::query_scalar("SELECT count(*) FROM api_cloud_workspaces WHERE request_config->>'commandDeliveryMode' IS DISTINCT FROM $1")
        .bind(zuse_protocol::cloud_task_commands::MODE)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(older, 0);
    pool.close().await;
    admin.close().await;
}
