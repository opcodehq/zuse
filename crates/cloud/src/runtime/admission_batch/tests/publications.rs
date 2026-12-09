//! Real PostgreSQL and provider HTTP exercise upload verification and runtime fences.
use super::asset_release::{WS, access, fixture};
use super::*;
use base64::Engine as _;
use zuse_protocol::publications::*;
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn publication_uploads_verify_bytes_before_activation_and_outlive_computers() {
    let fixture = fixture(&[]).await;
    sqlx::raw_sql(crate::publications::MIGRATION)
        .execute(&fixture.pool)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let app = axum::Router::new().fallback(
        |method: axum::http::Method, uri: axum::http::Uri, body: axum::body::Bytes| async move {
            let path = uri.path();
            let result = if method == axum::http::Method::GET {
                json!([])
            } else if path.ends_with("/access/apps") {
                json!({"id":"11111111-1111-4111-8111-111111111111","aud":"test-audience"})
            } else if path.ends_with("/policies") {
                serde_json::from_slice(&body).unwrap()
            } else {
                json!({})
            };
            axum::Json(json!({"success":true,"result":result}))
        },
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let signing = ed25519_dalek::SigningKey::from_bytes(&[49; 32]);
    let jwk = json!({"kty":"OKP","crv":"Ed25519","d":b64.encode([49u8;32]),"x":b64.encode(signing.verifying_key().as_bytes())});
    let mut control = RuntimeControl::from_pool(
        fixture.application.clone(),
        crate::crypto::MasterKey::parse(&b64.encode([48u8; 32])).unwrap(),
        crate::tickets::TicketSigner::from_jwk(&jwk.to_string(), "https://api.example.test")
            .unwrap(),
    )
    .with_preview_provider(crate::tunnels::previews::PreviewProvider::for_test(origin));
    control.publications = Some(crate::publications::Config::for_test(
        fixture.objects.clone(),
    ));
    let bytes = b"<h1>immutable report</h1>";
    let begin = BeginRequest {
        publication_id: uuid::Uuid::new_v4().to_string(),
        request_id: uuid::Uuid::new_v4().to_string(),
        name: "Published report".into(),
        files: vec![FileSpec {
            path: "index.html".into(),
            sha256: format!("{:x}", sha2::Sha256::digest(bytes)),
            size: bytes.len() as u64,
            content_type: "text/html".into(),
        }],
    };
    assert_eq!(
        control
            .publication_begin(WS, "forged", begin.clone())
            .await
            .unwrap_err()
            .code,
        "workspace_runtime_fenced"
    );
    let response = control
        .publication_begin(WS, "runtime-fixture", begin.clone())
        .await
        .unwrap();
    assert_eq!(response.publication.visibility, Visibility::Private);
    assert_eq!(response.publication.state, "draft");
    let retry = control
        .publication_begin(WS, "runtime-fixture", begin.clone())
        .await
        .unwrap();
    assert_eq!(response.version_id, retry.version_id);
    let mut collision = begin.clone();
    collision.name = "Different".into();
    assert_eq!(
        control
            .publication_begin(WS, "runtime-fixture", collision)
            .await
            .unwrap_err()
            .code,
        "publication_idempotency_conflict"
    );
    let commit = CommitRequest {
        publication_id: begin.publication_id.clone(),
        version_id: response.version_id.clone(),
        request_id: begin.request_id.clone(),
    };
    assert_eq!(
        control
            .publication_commit(WS, "runtime-fixture", commit.clone())
            .await
            .unwrap_err()
            .code,
        "publication_upload_incomplete"
    );
    let wrong = vec![b'x'; bytes.len()];
    fixture.objects.put_link(&response.uploads[0].url, &wrong);
    assert_eq!(
        control
            .publication_commit(WS, "runtime-fixture", commit.clone())
            .await
            .unwrap_err()
            .code,
        "publication_upload_checksum_mismatch"
    );
    fixture.objects.put_link(&response.uploads[0].url, bytes);
    let publication = control
        .publication_commit(WS, "runtime-fixture", commit.clone())
        .await
        .unwrap();
    assert_eq!(publication.state, "active");
    assert_eq!(publication.revision, 2);
    assert_eq!(
        control
            .publication_commit(WS, "runtime-fixture", commit)
            .await
            .unwrap()
            .revision,
        2
    );
    let host = reqwest::Url::parse(&publication.url)
        .unwrap()
        .host_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        control
            .publication_resolve_spa(&host, "/nested/route", true)
            .await
            .unwrap()["size"],
        bytes.len()
    );
    assert!(
        control
            .publication_resolve_spa(&host, "/missing.js", true)
            .await
            .is_err()
    );
    let public = control
        .publication_mutate(
            &access(),
            &begin.publication_id,
            MutationRequest {
                request_id: uuid::Uuid::new_v4().to_string(),
                expected_revision: 2,
            },
            Some(Visibility::Public),
            Some(vec!["user-recipient".into()]),
        )
        .await
        .unwrap();
    assert_eq!(public.visibility, Visibility::Public);
    let mut next = begin.clone();
    next.request_id = uuid::Uuid::new_v4().to_string();
    assert_eq!(
        control
            .publication_begin(WS, "runtime-fixture", next.clone())
            .await
            .unwrap_err()
            .code,
        "publication_public_update_requires_private"
    );
    control
        .publication_mutate(
            &access(),
            &begin.publication_id,
            MutationRequest {
                request_id: uuid::Uuid::new_v4().to_string(),
                expected_revision: 3,
            },
            Some(Visibility::Private),
            None,
        )
        .await
        .unwrap();
    let pending = control
        .publication_begin(WS, "runtime-fixture", next)
        .await
        .unwrap();
    fixture.objects.put_link(&pending.uploads[0].url, bytes);
    sqlx::query(
        "UPDATE api_cloud_workspaces SET runtime_credential_hash='replaced' WHERE workspace_id=$1",
    )
    .bind(WS)
    .execute(&fixture.application)
    .await
    .unwrap();
    assert_eq!(
        control
            .publication_commit(
                WS,
                "runtime-fixture",
                CommitRequest {
                    publication_id: begin.publication_id.clone(),
                    version_id: pending.version_id,
                    request_id: uuid::Uuid::new_v4().to_string()
                }
            )
            .await
            .unwrap_err()
            .code,
        "workspace_runtime_fenced"
    );
    sqlx::query("UPDATE api_cloud_workspaces SET state='deleted',desired_state='deleted' WHERE workspace_id=$1").bind(WS).execute(&fixture.application).await.unwrap();
    assert_eq!(
        control.publication_resolve(&host, "/").await.unwrap()["versionId"],
        response.version_id,
        "runtime deletion does not change publication bytes"
    );
    let unpublish = control
        .publication_mutate(
            &access(),
            &begin.publication_id,
            MutationRequest {
                request_id: uuid::Uuid::new_v4().to_string(),
                expected_revision: 4,
            },
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(unpublish.state, "unpublished");
    assert!(control.publication_resolve(&host, "/").await.is_err());
    server.abort();
    fixture.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn preview_settings_stop_and_startup_are_durable_without_passive_activity() {
    use crate::runtime::preview_controls::{
        AccessRequest, ConfigureRequest, RuntimeConfigureRequest, StopRequest,
    };
    let fixture = fixture(&[]).await;
    let control = &fixture.control;
    let service = uuid::Uuid::new_v4().to_string();
    let registry = json!({"revision":1,"recipients":[],"revoked":false,"services":[{"id":service,"name":"Application","url":"https://service.previews.example","port":5173,"revision":1,"disabled":false,"lastSeenAt":fixture.now}],"receipts":[]});
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{cloudPreviews}',$2),last_activity_at=$3 WHERE workspace_id=$1").bind(WS).bind(registry).bind(fixture.now-60000).execute(&fixture.application).await.unwrap();
    let before: (i64, i64) = sqlx::query_as(
        "SELECT revision,last_activity_at FROM api_cloud_workspaces WHERE workspace_id=$1",
    )
    .bind(WS)
    .fetch_one(&fixture.application)
    .await
    .unwrap();
    let listing = control.preview_list(WS, &access()).await.unwrap();
    assert_eq!(listing["services"][0]["port"], 5173);
    let after: (i64, i64) = sqlx::query_as(
        "SELECT revision,last_activity_at FROM api_cloud_workspaces WHERE workspace_id=$1",
    )
    .bind(WS)
    .fetch_one(&fixture.application)
    .await
    .unwrap();
    assert_eq!(before, after, "listing neither wakes nor counts as work");
    let mut configure = ConfigureRequest {
        request_id: uuid::Uuid::new_v4().to_string(),
        expected_revision: 1,
        start_command: "bun run dev --port 5173".into(),
        relative_cwd: "../escape".into(),
    };
    assert_eq!(
        control
            .preview_configure(WS, &service, &access(), configure.clone())
            .await
            .unwrap_err()
            .code,
        "invalid_preview_configuration"
    );
    configure.relative_cwd = "apps/web".into();
    let configured = control
        .preview_configure(WS, &service, &access(), configure.clone())
        .await
        .unwrap();
    assert_eq!(configured["revision"], 2);
    assert_eq!(
        control
            .preview_configure(WS, &service, &access(), configure.clone())
            .await
            .unwrap()["revision"],
        2
    );
    let startup = control
        .preview_startup(WS, "runtime-fixture")
        .await
        .unwrap();
    assert_eq!(startup["services"][0]["relativeCwd"], "apps/web");
    let stopped = control
        .preview_stop(
            WS,
            &service,
            &access(),
            StopRequest {
                request_id: uuid::Uuid::new_v4().to_string(),
                expected_revision: 2,
            },
        )
        .await
        .unwrap();
    assert_eq!(stopped["services"][0]["state"], "stopped");
    assert!(
        control
            .preview_startup(WS, "runtime-fixture")
            .await
            .unwrap()["services"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    configure.expected_revision = 3;
    configure.request_id = uuid::Uuid::new_v4().to_string();
    assert_eq!(
        control
            .preview_runtime_configure(
                WS,
                "forged",
                RuntimeConfigureRequest {
                    service_id: service.clone(),
                    request_id: configure.request_id.clone(),
                    expected_revision: configure.expected_revision,
                    start_command: configure.start_command.clone(),
                    relative_cwd: configure.relative_cwd.clone()
                }
            )
            .await
            .unwrap_err()
            .code,
        "workspace_runtime_fenced"
    );
    let enabled = control
        .preview_runtime_configure(
            WS,
            "runtime-fixture",
            RuntimeConfigureRequest {
                service_id: service,
                request_id: configure.request_id,
                expected_revision: configure.expected_revision,
                start_command: configure.start_command,
                relative_cwd: configure.relative_cwd,
            },
        )
        .await
        .unwrap();
    assert_eq!(enabled["revision"], 4);
    let revoked = control
        .preview_access(
            WS,
            &access(),
            AccessRequest {
                request_id: uuid::Uuid::new_v4().to_string(),
                expected_revision: 4,
                recipients: vec!["user-recipient".into()],
                revoked: Some(true),
            },
        )
        .await
        .unwrap();
    assert_eq!(revoked["revision"], 5);
    assert_eq!(revoked["recipients"], json!(["user-recipient"]));
    assert!(
        control
            .preview_startup(WS, "runtime-fixture")
            .await
            .unwrap()["services"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    fixture.close().await;
}
