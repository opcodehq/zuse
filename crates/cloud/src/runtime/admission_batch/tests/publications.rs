//! Real PostgreSQL and provider HTTP exercise upload verification and runtime fences.
use super::asset_release::{WS, access, fixture};
use super::*;
use crate::runtime::publications::Change;
use base64::Engine as _;
use zuse_protocol::publications::*;
fn request(expected_revision: i64) -> MutationRequest {
    MutationRequest {
        request_id: uuid::Uuid::new_v4().to_string(),
        expected_revision,
    }
}
fn code<T>(result: Result<T, ApiError>) -> &'static str {
    result.err().unwrap().code
}
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn publication_uploads_verify_bytes_before_activation_and_outlive_computers() {
    let fixture = fixture(&[]).await;
    sqlx::raw_sql(crate::runtime::publications::MIGRATION)
        .execute(&fixture.pool)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    // Every Access policy the provider is asked to save, in order.
    let decisions = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let saved = decisions.clone();
    let app = axum::Router::new().fallback(
        move |method: axum::http::Method, uri: axum::http::Uri, body: axum::body::Bytes| async move {
            let path = uri.path();
            let result = if method == axum::http::Method::GET {
                json!([])
            } else if path.ends_with("/access/apps") {
                json!({"id":"11111111-1111-4111-8111-111111111111","aud":"test-audience"})
            } else if path.ends_with("/policies") {
                let policy: Value = serde_json::from_slice(&body).unwrap();
                let decision = policy["decision"].as_str().unwrap_or_default().to_owned();
                saved.lock().unwrap().push(decision);
                policy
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
    );
    control.preview_provider = Some(crate::tunnels::previews::PreviewProvider::for_test(origin));
    control.publications = Some(crate::runtime::publications::Config::for_test(
        fixture.objects.clone(),
    ));
    let bytes = b"<h1>immutable report</h1>";
    let first = BeginRequest {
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
    let id = first.publication_id.as_str();
    let owner = access();
    let begin = |credential: &'static str, request: &str, name: &str| {
        let mut r = first.clone();
        r.request_id = request.into();
        r.name = name.into();
        control.publication_begin(WS, credential, r)
    };
    let commit = |version: &str, request: &str| {
        control.publication_commit(
            WS,
            "runtime-fixture",
            CommitRequest {
                publication_id: id.into(),
                version_id: version.into(),
                request_id: request.into(),
            },
        )
    };
    let change =
        |r: MutationRequest, change: Change| control.publication_change(&owner, id, r, change);
    let (name, request_id) = (first.name.as_str(), first.request_id.as_str());
    assert_eq!(
        code(begin("forged", request_id, name).await),
        "workspace_runtime_fenced"
    );
    let response = begin("runtime-fixture", request_id, name).await.unwrap();
    assert_eq!(response.publication.visibility, Visibility::Private);
    assert_eq!(response.publication.state, "draft");
    let v1 = response.version_id.as_str();
    let retry = begin("runtime-fixture", request_id, name).await.unwrap();
    assert_eq!(retry.version_id, v1);
    assert_eq!(
        code(begin("runtime-fixture", request_id, "Different").await),
        "publication_idempotency_conflict"
    );
    assert_eq!(
        code(commit(v1, request_id).await),
        "publication_upload_incomplete"
    );
    let wrong = vec![b'x'; bytes.len()];
    fixture.objects.put_link(&response.uploads[0].url, &wrong);
    assert_eq!(
        code(commit(v1, request_id).await),
        "publication_upload_checksum_mismatch"
    );
    fixture.objects.put_link(&response.uploads[0].url, bytes);
    let publication = commit(v1, request_id).await.unwrap();
    assert_eq!(publication.state, "active");
    assert_eq!(publication.revision, 2);
    assert_eq!(commit(v1, request_id).await.unwrap().revision, 2, "replay");
    let host = publication.url[8..publication.url.len() - 1].to_owned();
    let resolved = control.publication_resolve(&host, "/nested/route", true);
    let resolved = resolved.await.unwrap();
    assert_eq!(resolved["size"], bytes.len());
    assert_eq!(resolved["visibility"], "private");
    assert_eq!(resolved["accessAudience"], "test-audience");
    let foreign = format!("p-{id}.evil.test");
    assert!(
        control
            .publication_resolve(&foreign, "/", false)
            .await
            .is_err()
    );

    let other = crate::access::Access {
        actor: crate::auth::Principal {
            account_id: "user-other".into(),
        },
        scope: crate::access::Scope::Personal,
        owner_id: "user-other".into(),
        membership: None,
    };
    assert!(control.publication_get(&other, id).await.is_err());
    let foreign_change = control.publication_change(&other, id, request(2), Change::Unpublish);
    assert!(foreign_change.await.is_err());
    let public = Change::Visibility {
        visibility: Visibility::Public,
        recipients: Some(vec!["user-recipient".into()]),
    };
    let public = change(request(2), public).await.unwrap();
    assert_eq!(public.visibility, Visibility::Public);
    assert_eq!(public.recipients, ["user-recipient"]);
    let second_request = uuid::Uuid::new_v4().to_string();
    assert_eq!(
        code(begin("runtime-fixture", &second_request, name).await),
        "publication_public_update_requires_private"
    );
    let private = Change::Visibility {
        visibility: Visibility::Private,
        recipients: None,
    };
    let private = change(request(3), private).await.unwrap();
    assert_eq!(
        private.recipients,
        ["user-recipient"],
        "recipients are kept"
    );
    let second = begin("runtime-fixture", &second_request, name)
        .await
        .unwrap();
    fixture.objects.put_link(&second.uploads[0].url, bytes);
    let current = commit(&second.version_id, &second_request).await.unwrap();
    assert_eq!(current.version_id, Some(second.version_id));
    let rollback = request(5);
    let activate = || Change::Activate {
        version_id: v1.into(),
    };
    let restored = change(rollback.clone(), activate()).await.unwrap();
    assert_eq!(restored.revision, 6);
    assert_eq!(restored.version_id.as_deref(), Some(v1));
    let replayed = change(rollback, activate()).await.unwrap();
    assert_eq!(replayed.revision, 6, "replay does not activate twice");

    let draft_request = uuid::Uuid::new_v4().to_string();
    let draft = begin("runtime-fixture", &draft_request, name)
        .await
        .unwrap();
    fixture.objects.put_link(&draft.uploads[0].url, bytes);
    let uncommitted = Change::Activate {
        version_id: draft.version_id.clone(),
    };
    assert_eq!(
        code(change(request(6), uncommitted).await),
        "publication_version_uncommitted"
    );

    // The computer that published it switches it itself, through the same
    // change as the admin switch: the Access bypass goes on and comes off,
    // and reads say the Intern did it.
    let by_computer = |request_id: String, expected_revision: i64, visibility: Visibility| {
        control.publication_runtime_visibility(
            WS,
            "runtime-fixture",
            id,
            RuntimeVisibilityRequest {
                request_id,
                expected_revision,
                visibility,
                actor_name: Some("Captain\n".into()),
            },
        )
    };
    let forged = control.publication_runtime_visibility(
        WS,
        "forged",
        id,
        RuntimeVisibilityRequest {
            request_id: uuid::Uuid::new_v4().to_string(),
            expected_revision: 6,
            visibility: Visibility::Public,
            actor_name: None,
        },
    );
    assert_eq!(code(forged.await), "workspace_runtime_fenced");
    decisions.lock().unwrap().clear();
    let public_request = uuid::Uuid::new_v4().to_string();
    let made_public = by_computer(public_request.clone(), 6, Visibility::Public)
        .await
        .unwrap();
    assert_eq!(made_public.visibility, Visibility::Public);
    assert_eq!(made_public.revision, 7);
    assert_eq!(
        made_public.recipients,
        ["user-recipient"],
        "recipients kept"
    );
    let actor = made_public.visibility_changed_by.clone().unwrap();
    assert_eq!(actor.kind, ActorKind::Computer);
    assert_eq!(actor.id, WS);
    assert_eq!(
        actor.name.as_deref(),
        Some("Captain"),
        "control characters dropped"
    );
    assert_eq!(*decisions.lock().unwrap(), ["bypass"]);
    let replay = by_computer(public_request, 6, Visibility::Public).await;
    assert_eq!(replay.unwrap().revision, 7, "a retry replays its receipt");
    assert_eq!(
        decisions.lock().unwrap().len(),
        1,
        "and leaves Access alone"
    );
    let read = control.publication_get(&owner, id).await.unwrap();
    assert_eq!(read.visibility_changed_by, Some(actor.clone()));
    let runtime_read = control.publication_runtime_list(WS, "runtime-fixture");
    assert_eq!(
        runtime_read.await.unwrap()["publications"][0]["visibilityChangedBy"]["name"],
        "Captain"
    );
    let resolved = control.publication_resolve(&host, "/", false).await;
    assert_eq!(resolved.unwrap()["visibility"], "public");
    let made_private = by_computer(uuid::Uuid::new_v4().to_string(), 7, Visibility::Private)
        .await
        .unwrap();
    assert_eq!(made_private.visibility, Visibility::Private);
    assert_eq!(made_private.revision, 8);
    assert_eq!(*decisions.lock().unwrap(), ["bypass", "allow"]);
    // Another computer's publication is refused before Access is touched.
    let foreign_id = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO zuse_rust_publications(publication_id,owner_id,workspace_id,source_policy,name,hostname,access_audience,access_team_domain,created_at,updated_at) VALUES($1,'user-test','other-computer','{}','Other',$2,'a','t',1,1)").bind(&foreign_id).bind(format!("p-{foreign_id}.publish.example")).execute(&fixture.pool).await.unwrap();
    let foreign = control.publication_runtime_visibility(
        WS,
        "runtime-fixture",
        &foreign_id,
        RuntimeVisibilityRequest {
            request_id: uuid::Uuid::new_v4().to_string(),
            expected_revision: 1,
            visibility: Visibility::Public,
            actor_name: None,
        },
    );
    assert_eq!(code(foreign.await), "publication_workspace_mismatch");
    assert_eq!(decisions.lock().unwrap().len(), 2);
    sqlx::query("DELETE FROM zuse_rust_publications WHERE publication_id=$1")
        .bind(&foreign_id)
        .execute(&fixture.pool)
        .await
        .unwrap();
    // An admin's later switch is recorded as theirs.
    let by_admin = Change::Visibility {
        visibility: Visibility::Private,
        recipients: None,
    };
    let by_admin = change(request(8), by_admin).await.unwrap();
    let admin = by_admin.visibility_changed_by.unwrap();
    assert_eq!(
        (admin.kind, admin.id.as_str()),
        (ActorKind::Person, "user-test")
    );
    sqlx::query(
        "UPDATE api_cloud_workspaces SET runtime_credential_hash='replaced' WHERE workspace_id=$1",
    )
    .bind(WS)
    .execute(&fixture.application)
    .await
    .unwrap();
    assert_eq!(
        code(commit(&draft.version_id, &draft_request).await),
        "workspace_runtime_fenced"
    );
    sqlx::query("UPDATE api_cloud_workspaces SET state='deleted',desired_state='deleted' WHERE workspace_id=$1").bind(WS).execute(&fixture.application).await.unwrap();
    let survived = control
        .publication_resolve(&host, "/", false)
        .await
        .unwrap();
    assert_eq!(
        survived["versionId"], v1,
        "computer deletion keeps the bytes"
    );
    let listed = control.publication_list(&owner, None).await.unwrap();
    assert_eq!(listed["publications"].as_array().unwrap().len(), 1);
    let versions = control.publication_versions(&owner, id).await.unwrap();
    assert_eq!(versions["versions"].as_array().unwrap().len(), 3);

    let unpublish = request(9);
    let removed = change(unpublish.clone(), Change::Unpublish).await.unwrap();
    assert_eq!(removed.state, "unpublished");
    assert_eq!(removed.revision, 10);
    assert_eq!(
        removed.visibility_changed_by.unwrap().kind,
        ActorKind::Person,
        "other changes keep who last switched visibility"
    );
    let replayed = change(unpublish.clone(), Change::Unpublish).await.unwrap();
    assert_eq!(replayed.revision, 10);
    let reused = MutationRequest {
        expected_revision: 999,
        ..unpublish
    };
    assert_eq!(
        code(change(reused, Change::Unpublish).await),
        "publication_idempotency_conflict"
    );
    assert!(
        control
            .publication_resolve(&host, "/", false)
            .await
            .is_err(),
        "an older active version cannot bypass unpublish"
    );
    server.abort();
    fixture.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn preview_settings_stop_and_startup_are_durable_without_passive_activity() {
    use crate::runtime::previews::{AccessRequest, Caller, ConfigureRequest, StopRequest};
    let fixture = fixture(&[]).await;
    let control = &fixture.control;
    let service = uuid::Uuid::new_v4().to_string();
    let registry = json!({"revision":1,"recipients":[],"revoked":false,"services":[{"id":service,"name":"Application","url":"https://service.previews.example","port":5173,"revision":1,"disabled":false,"lastSeenAt":fixture.now}],"receipts":[]});
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{cloudPreviews}',$2),last_activity_at=$3 WHERE workspace_id=$1").bind(WS).bind(registry).bind(fixture.now-60000).execute(&fixture.application).await.unwrap();
    let observed = || {
        sqlx::query_as::<_, (i64, i64)>(
            "SELECT revision,last_activity_at FROM api_cloud_workspaces WHERE workspace_id=$1",
        )
        .bind(WS)
        .fetch_one(&fixture.application)
    };
    let before = observed().await.unwrap();
    let owner = access();
    let listing = control.preview_list(WS, &owner).await.unwrap();
    assert_eq!(listing["services"][0]["port"], 5173);
    assert_eq!(listing["services"][0]["state"], "ready");
    assert_eq!(
        before,
        observed().await.unwrap(),
        "listing neither wakes nor counts as work"
    );
    let mut configure = ConfigureRequest {
        request_id: uuid::Uuid::new_v4().to_string(),
        expected_revision: 1,
        start_command: "bun run dev --port 5173".into(),
        relative_cwd: "../escape".into(),
    };
    let person = || Caller::Person(&owner);
    let configured = |caller, r| control.preview_configure(WS, &service, caller, r);
    assert_eq!(
        code(configured(person(), configure.clone()).await),
        "invalid_preview_configuration"
    );
    configure.relative_cwd = "apps/web".into();
    for _ in 0..2 {
        let result = configured(person(), configure.clone()).await.unwrap();
        assert_eq!(result["revision"], 2, "a retry replays its result");
    }
    let startup = || control.preview_startup(WS, "runtime-fixture");
    let started = startup().await.unwrap();
    assert_eq!(started["services"][0]["relativeCwd"], "apps/web");
    let stop = StopRequest {
        request_id: uuid::Uuid::new_v4().to_string(),
        expected_revision: 2,
    };
    let stopped = control.preview_stop(WS, &service, &owner, stop).await;
    assert_eq!(stopped.unwrap()["services"][0]["state"], "stopped");
    let stopped = || async { startup().await.unwrap()["services"] == json!([]) };
    assert!(stopped().await);
    configure.expected_revision = 3;
    configure.request_id = uuid::Uuid::new_v4().to_string();
    assert_eq!(
        code(configured(Caller::Runtime("forged"), configure.clone()).await),
        "workspace_runtime_fenced"
    );
    let enabled = configured(Caller::Runtime("runtime-fixture"), configure).await;
    assert_eq!(enabled.unwrap()["revision"], 4);
    let revoke = AccessRequest {
        request_id: uuid::Uuid::new_v4().to_string(),
        expected_revision: 4,
        recipients: vec!["user-recipient".into()],
        revoked: Some(true),
    };
    let revoked = control.preview_access(WS, &owner, revoke.clone()).await;
    let revoked = revoked.unwrap();
    assert_eq!(revoked["revision"], 5);
    assert_eq!(revoked["recipients"], json!(["user-recipient"]));
    let reused = AccessRequest {
        recipients: vec![],
        ..revoke
    };
    assert_eq!(
        code(control.preview_access(WS, &owner, reused).await),
        "preview_idempotency_conflict"
    );
    assert!(stopped().await);

    sqlx::raw_sql(crate::account_deletion::MIGRATION)
        .execute(&fixture.pool)
        .await
        .unwrap();
    let identity = Arc::new(Members(tokio::sync::Mutex::new(vec![
        member("user-admin", "mem-admin", "admin", "active"),
        member("user-granted", "mem-granted", "member", "active"),
        member("user-denied", "mem-denied", "member", "active"),
        member("user-departed", "mem-departed", "admin", "inactive"),
    ])));
    let team = json!({"account_id":"organization:org-test","request_config":{"sharingPolicy":{"audience":"private","permission":"view","creatorSubject":"user-creator","creatorMembershipId":"mem-creator","grants":[{"membershipId":"mem-granted","permission":"view"}]},"cloudPreviews":{"recipients":["user-invited"]}}});
    let personal = |recipients: &[&str]| json!({"account_id":"user-owner","request_config":{"cloudPreviews":{"recipients":recipients}}});
    let subjects =
        |row: Value| async move { control.preview_subjects(&row).await.map_err(|e| e.code) };
    assert_eq!(
        subjects(team.clone()).await,
        Err("workspace_scope_authority_required")
    );
    control
        .configure_scope_authority(identity.clone(), None, vec!["org-test".into()])
        .unwrap();
    assert_eq!(
        subjects(team.clone()).await.unwrap(),
        ["user-granted", "user-invited"]
    );
    identity
        .0
        .lock()
        .await
        .retain(|m| m.user_id != "user-granted");
    assert_eq!(subjects(team.clone()).await.unwrap(), ["user-invited"]);
    assert_eq!(
        subjects(personal(&["user-invited", "user-owner"]))
            .await
            .unwrap(),
        ["user-invited", "user-owner"]
    );
    sqlx::query("INSERT INTO zuse_rust_account_deletions(account_id,requested_at,next_attempt_at) VALUES('user-invited',1,1),('user-owner',2,2)").execute(&fixture.pool).await.unwrap();
    assert_eq!(subjects(team).await, Err("invalid_preview_audience"));
    assert_eq!(
        subjects(personal(&["user-admin"])).await,
        Err(crate::account_deletion::DELETED)
    );
    fixture.close().await;
}

struct Members(tokio::sync::Mutex<Vec<crate::auth::Membership>>);
#[async_trait::async_trait]
impl crate::auth::Identity for Members {
    async fn verify(&self, _: &str) -> Result<crate::auth::Principal, ApiError> {
        unreachable!()
    }
    async fn membership(&self, _: &str, _: &str) -> Result<crate::auth::Membership, ApiError> {
        unreachable!()
    }
    async fn organization_members(
        &self,
        _: &str,
    ) -> Result<Vec<crate::auth::Membership>, ApiError> {
        Ok(self.0.lock().await.clone())
    }
}
fn member(user: &str, id: &str, role: &str, status: &str) -> crate::auth::Membership {
    serde_json::from_value(json!({"id":id,"user_id":user,"organization_id":"org-test","status":status,"role":{"slug":role}})).unwrap()
}
