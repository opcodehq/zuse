use super::*;
#[test]
fn manifest_paths_and_sizes_are_bounded() {
    for p in [
        "../secret",
        "/root",
        "a//b",
        "a/./b",
        "a/%2e/b",
        "a\\b",
        "a?b",
        "a#b",
        "x\n",
    ] {
        assert!(!valid_path(p), "{p}")
    }
    for p in ["index.html", "assets/app.js", "report.txt", "a b/é.txt"] {
        assert!(valid_path(p), "{p}")
    }
    let mut r = BeginRequest {
        publication_id: uuid::Uuid::new_v4().to_string(),
        request_id: uuid::Uuid::new_v4().to_string(),
        name: "Site".into(),
        files: vec![FileSpec {
            path: "index.html".into(),
            sha256: "a".repeat(64),
            size: 12,
            content_type: "text/html".into(),
        }],
    };
    assert_eq!(validate(&r).unwrap(), 12);
    r.files.push(r.files[0].clone());
    assert!(validate(&r).is_err());
    r.files.pop();
    r.files[0].size = 32 * 1024 * 1024 + 1;
    assert!(validate(&r).is_err());
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn durable_versions_visibility_receipts_and_revocation() {
    use base64::Engine as _;
    use sqlx::postgres::PgPoolOptions;
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated PostgreSQL required");
    let admin = PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .unwrap();
    let schema = format!("publication_test_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let target = schema.clone();
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .after_connect(move |c, _| {
            let target = target.clone();
            Box::pin(async move {
                sqlx::query(&format!("SET search_path TO {target}"))
                    .execute(c)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    sqlx::raw_sql(MIGRATION).execute(&pool).await.unwrap();
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let signing = ed25519_dalek::SigningKey::from_bytes(&[49; 32]);
    let jwk = json!({"kty":"OKP","crv":"Ed25519","d":b64.encode([49u8;32]),"x":b64.encode(signing.verifying_key().as_bytes())});
    let mut control = RuntimeControl::from_pool(
        pool.clone(),
        crate::crypto::MasterKey::parse(&b64.encode([48u8; 32])).unwrap(),
        crate::tickets::TicketSigner::from_jwk(&jwk.to_string(), "https://api.example.test")
            .unwrap(),
    );
    control.publications = Some(Config {
        objects: Arc::new(
            R2::new("https://fixture.invalid/", "bucket", "access", "secret").unwrap(),
        ),
        domain: "pub.example.test".into(),
        edge_token: "service-token-000000000000000000000000000"
            .to_owned()
            .into(),
    });
    let id = uuid::Uuid::new_v4().to_string();
    let v1 = uuid::Uuid::new_v4().to_string();
    let v2 = uuid::Uuid::new_v4().to_string();
    let draft = uuid::Uuid::new_v4().to_string();
    let host = format!("p-{id}.pub.example.test");
    sqlx::query("INSERT INTO zuse_rust_publications(publication_id,owner_id,workspace_id,source_policy,name,hostname,access_audience,access_team_domain,state,active_version_id,created_at,updated_at) VALUES($1,'user-test','removed-workspace','{}','Report',$2,'audience','team.example.test','active',$3,1,1)").bind(&id).bind(&host).bind(&v1).execute(&pool).await.unwrap();
    for (version, state) in [
        (&v1, "committed"),
        (&v2, "committed"),
        (&draft, "uploading"),
    ] {
        sqlx::query("INSERT INTO zuse_rust_publication_versions(version_id,publication_id,request_id,fingerprint,manifest,size_bytes,base_revision,state,created_at) VALUES($1,$2,$1,'digest',$3,5,1,$4,1)").bind(version).bind(&id).bind(json!([FileSpec{path:"index.html".into(),sha256:"a".repeat(64),size:5,content_type:"text/html".into()}])).bind(state).execute(&pool).await.unwrap();
    }
    let access = Access {
        actor: crate::auth::Principal {
            account_id: "user-test".into(),
        },
        scope: crate::access::Scope::Personal,
        owner_id: "user-test".into(),
        membership: None,
    };
    assert_eq!(
        control.publication_list(&access, None).await.unwrap()["publications"]
            .as_array()
            .unwrap()
            .len(),
        1,
        "survives absent source workspace"
    );
    let resolved = control.publication_resolve(&host, "/").await.unwrap();
    assert_eq!(resolved["visibility"], "private");
    assert_eq!(resolved["versionId"], v1);
    assert_eq!(resolved["accessAudience"], "audience");
    let report = FileSpec {
        path: "report.pdf".into(),
        sha256: "b".repeat(64),
        size: 5,
        content_type: "application/pdf".into(),
    };
    sqlx::query("UPDATE zuse_rust_publication_versions SET manifest=$2 WHERE version_id=$1")
        .bind(&v1)
        .bind(json!([report.clone()]))
        .execute(&pool)
        .await
        .unwrap();
    let download = control.publication_resolve(&host, "/").await.unwrap();
    assert_eq!(download["contentType"], "application/pdf");
    assert_eq!(download["path"], "report.pdf");
    assert!(download["storageKey"].as_str().unwrap().ends_with("/0"));
    sqlx::query("UPDATE zuse_rust_publication_versions SET manifest=$2 WHERE version_id=$1")
        .bind(&v1)
        .bind(json!([
            report,
            FileSpec {
                path: "notes/readme.txt".into(),
                sha256: "c".repeat(64),
                size: 7,
                content_type: "text/plain".into()
            }
        ]))
        .execute(&pool)
        .await
        .unwrap();
    let listing = control.publication_resolve(&host, "/").await.unwrap();
    assert_eq!(listing["listing"].as_array().unwrap().len(), 2);
    assert_eq!(listing["listing"][0]["path"], "report.pdf");
    assert!(listing.get("storageKey").is_none());
    assert_eq!(listing["visibility"], "private");
    assert_eq!(
        control
            .publication_resolve(&host, "/report.pdf")
            .await
            .unwrap()["contentType"],
        "application/pdf"
    );

    assert!(
        control
            .publication_resolve(&host, "/%2e%2e/index.html")
            .await
            .is_err()
    );
    assert!(
        control
            .publication_resolve(&format!("p-{id}.evil.test"), "/")
            .await
            .is_err()
    );
    let activation = ActivateRequest {
        request_id: uuid::Uuid::new_v4().to_string(),
        version_id: v2.clone(),
        expected_revision: 1,
    };
    let result = control
        .publication_activate(&access, &id, activation.clone())
        .await
        .unwrap();
    assert_eq!(result.version_id, Some(v2.clone()));
    assert_eq!(result.revision, 2);
    assert_eq!(
        control
            .publication_activate(&access, &id, activation)
            .await
            .unwrap()
            .revision,
        2,
        "replay does not activate twice"
    );
    assert_eq!(
        control
            .publication_activate(
                &access,
                &id,
                ActivateRequest {
                    request_id: uuid::Uuid::new_v4().to_string(),
                    version_id: draft,
                    expected_revision: 2
                }
            )
            .await
            .unwrap_err()
            .code,
        "publication_version_uncommitted"
    );
    assert_eq!(
        control.publication_resolve(&host, "/").await.unwrap()["versionId"],
        v2
    );
    let unpublish = MutationRequest {
        request_id: uuid::Uuid::new_v4().to_string(),
        expected_revision: 2,
    };
    let removed = control
        .publication_mutate(&access, &id, unpublish.clone(), None, None)
        .await
        .unwrap();
    assert_eq!(removed.state, "unpublished");
    assert_eq!(removed.revision, 3);
    assert_eq!(
        control
            .publication_mutate(&access, &id, unpublish.clone(), None, None)
            .await
            .unwrap()
            .revision,
        3
    );
    assert_eq!(
        control
            .publication_mutate(
                &access,
                &id,
                MutationRequest {
                    request_id: unpublish.request_id,
                    expected_revision: 999
                },
                None,
                None
            )
            .await
            .unwrap_err()
            .code,
        "publication_idempotency_conflict"
    );
    assert!(
        control.publication_resolve(&host, "/").await.is_err(),
        "old active version cannot bypass unpublish"
    );
    let denied = Access {
        actor: crate::auth::Principal {
            account_id: "other".into(),
        },
        scope: crate::access::Scope::Personal,
        owner_id: "other".into(),
        membership: None,
    };
    assert!(control.publication_get(&denied, &id).await.is_err());
    let mut tx = pool.begin().await.unwrap();
    let row = lock(&mut tx, &id).await.unwrap();
    let visibility = MutationRequest {
        request_id: uuid::Uuid::new_v4().to_string(),
        expected_revision: 3,
    };
    let changed = mutate(
        &mut tx,
        &row,
        "user-test",
        &visibility,
        Some(Visibility::Public),
        Some(vec!["user-recipient".into()]),
    )
    .await
    .unwrap();
    assert_eq!(changed.visibility, Visibility::Public);
    tx.commit().await.unwrap();
    let recipients: Value =
        sqlx::query_scalar("SELECT recipients FROM zuse_rust_publications WHERE publication_id=$1")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(recipients, json!(["user-recipient"]));
    assert_eq!(
        control.publication_versions(&access, &id).await.unwrap()["versions"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
