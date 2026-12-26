// Included by the isolated native authority fixture; no live identities or sockets.
async fn departure_closes_gateway_and_rejects_queued_author(
    pool: &PgPool,
    authority: &Arc<NativeGithub>,
    fixture: &Arc<Fixture>,
    original_config: &Value,
    public_api: &Router,
) {
    use axum::response::IntoResponse;
    use futures::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    use tower::ServiceExt;
    use zuse_protocol::cloud_commands as commands;
    use zuse_protocol::cloud_gateway::{RUST_PROTOCOL, RUST_RPC};
    // A separate authority object represents another API/worker process. Its
    // local membership counter never sees the accepted webhook.
    let source = &authority.config;
    let independent = Arc::new(NativeGithub {
        membership_epoch: std::sync::atomic::AtomicU64::new(0),
        observation_gates: Default::default(),
        fast_start_accounts: Default::default(),
        pool: pool.clone(),
        master: MasterKey::parse(&URL_SAFE_NO_PAD.encode([73; 32])).unwrap(),
        accounts: authority.accounts.clone(),
        http: authority.http.clone(),
        config: Config {
            origin: source.origin.clone(),
            app_id: source.app_id.clone(),
            slug: source.slug.clone(),
            client_id: source.client_id.clone(),
            client_secret: source.client_secret.clone(),
            webhook_secret: source.webhook_secret.clone(),
            signing_key: source.signing_key.clone(),
            api_origin: source.api_origin.clone(),
            oauth_origin: source.oauth_origin.clone(),
        },
    });
    let signing = ed25519_dalek::SigningKey::from_bytes(&[71; 32]);
    let jwk = json!({"kty":"OKP","crv":"Ed25519","d":URL_SAFE_NO_PAD.encode([71;32]),"x":URL_SAFE_NO_PAD.encode(signing.verifying_key().as_bytes())});
    let control = Arc::new(crate::runtime::RuntimeControl::from_pool(
        pool.clone(),
        MasterKey::parse(&URL_SAFE_NO_PAD.encode([73; 32])).unwrap(),
        crate::tickets::TicketSigner::from_jwk(&jwk.to_string(), "https://api.example.test")
            .unwrap(),
    ));
    control
        .configure_scope_authority(Arc::new(BrowserIdentity), Some(independent.clone()), true)
        .unwrap();
    for migration in [
        include_str!("../../../migrations/0002_gateway_leases.sql"),
        include_str!("../../../migrations/0003_command_mailbox.sql"),
    ] {
        sqlx::raw_sql(migration).execute(pool).await.unwrap();
    }
    sqlx::query("ALTER TABLE api_cloud_workspaces ADD COLUMN runtime_state text, ADD COLUMN failure_reason text").execute(pool).await.unwrap();
    let mut config = original_config.clone();
    config["rustActorId"] = json!("actor-two");
    config["rustCommandMailboxEnabled"] = json!(true);
    config["rustStorageEnrollment"]["phase"] = json!("committed");
    config["sharingPolicy"] = json!({"audience":"organization","permission":"edit","creatorSubject":"actor-two","creatorMembershipId":"membership-actor-two","grants":[],"revision":1});
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=$1,state='ready',runtime_state='online' WHERE workspace_id='task'").bind(&config).execute(pool).await.unwrap();
    let policy =
        json!({"githubOrgId":81,"installationId":9,"revision":"departure-policy","enabled":true});
    sqlx::query("INSERT INTO api_github_join_policies VALUES('team',9,$1,81)")
        .bind(policy)
        .execute(pool)
        .await
        .unwrap();
    for (actor, user) in [("actor-one", 42), ("actor-two", 43)] {
        sqlx::query("INSERT INTO api_github_enrollments VALUES('team',$1,9,$2)").bind(actor).bind(json!({"blocked":false,"githubUserId":user,"githubOrgId":81,"installationId":9,"revision":format!("enrollment-{actor}"),"memberId":format!("membership-{actor}")})).execute(pool).await.unwrap();
    }
    // This scenario exercises a paid team's delivery, not the plan gate.
    crate::inference::tests::subscription_fixture(pool).await;
    crate::inference::tests::fixture_subscription(pool, "organization:team", "cloud", now()).await;
    let member = access("actor-one");
    let mut admin = access("actor-two");
    admin.membership.as_mut().unwrap().role.slug = "admin".into();
    let envelope = |id: &str| commands::CommandEnvelope {
        protocol_version: commands::PROTOCOL_VERSION,
        workspace_id: "task".into(),
        session_id: id.into(),
        command_id: id.into(),
        kind: "messages.send".into(),
        fingerprint: format!("hmac-sha256:{}", "a".repeat(43)),
        schema_version: 1,
        key_version: 1,
        destruction_fence: 0,
        created_at: now(),
        iv: "fixture-iv".into(),
        ciphertext: "fixture-ciphertext".into(),
        dependencies: vec![],
        actor: None,
        author: None,
    };
    sealed(pool, &member, envelope("before-departure")).await;
    let lease_request = commands::LeaseRequest {
        complete_swap_token: None,
        storage_incarnation_id: "disk".into(),
        after_revision: None,
        settings_after: None,
        wait_ms: None,
        control_only: false,
        max_items: Some(1),
    };
    let leased = control
        .command_lease("task", "runtime-fixture", &lease_request, now())
        .await
        .unwrap();
    assert_eq!(leased.leases.len(), 1);
    let historical = &leased.leases[0];
    let ack = commands::RuntimeAcknowledgment {
        command_id: historical.command.command_id.clone(),
        lease_token: historical.lease_token.clone(),
        fingerprint: historical.command.fingerprint.clone(),
        state: commands::AcknowledgmentState::Applied,
        category: Some("completed-before-departure".into()),
        result_iv: Some("retained-iv".into()),
        result_ciphertext: Some("retained-ciphertext".into()),
    };
    control
        .command_ack("task", "runtime-fixture", &ack, now())
        .await
        .unwrap();
    let retained = control
        .command_status("task", &admin, "before-departure", false, now())
        .await
        .unwrap();
    // A team member's Slack request reaches the team computer. Its actor is
    // the nested Slack sender, which the lease check once read as no member
    // and rejected as revoked on its first lease.
    sealed(pool, &member, envelope("slack-request")).await;
    sent_from_slack(pool, &member, "slack-request").await;
    let slack = control
        .command_lease("task", "runtime-fixture", &lease_request, now())
        .await
        .unwrap();
    assert_eq!(
        slack.leases.len(),
        1,
        "a member's Slack request is delivered"
    );
    let slack = &slack.leases[0];
    assert_eq!(slack.command.command_id, "slack-request");
    assert_eq!(
        commands::CommandActor::parse(slack.command.actor.as_ref()),
        Some(commands::CommandActor::Slack {
            member: member.command_principal()
        })
    );
    control
        .command_ack(
            "task",
            "runtime-fixture",
            &commands::RuntimeAcknowledgment {
                command_id: slack.command.command_id.clone(),
                lease_token: slack.lease_token.clone(),
                fingerprint: slack.command.fingerprint.clone(),
                state: commands::AcknowledgmentState::Applied,
                category: None,
                result_iv: None,
                result_ciphertext: None,
            },
            now(),
        )
        .await
        .unwrap();
    sealed(pool, &member, envelope("pending-departure")).await;
    sealed(pool, &member, envelope("slack-pending-departure")).await;
    sent_from_slack(pool, &member, "slack-pending-departure").await;
    sealed(pool, &admin, envelope("admin-survives")).await;
    let cached_checks = fixture.membership_reads.load(Ordering::SeqCst);
    let mut tickets = std::collections::HashMap::new();
    for access in [&member, &admin] {
        let ticket = control
            .gateway_ticket(
                "task",
                access,
                RUST_PROTOCOL,
                Some(RUST_RPC),
                "departure-fixture",
                now(),
            )
            .await
            .unwrap();
        tickets.insert(
            access.actor.account_id.clone(),
            ticket["credential"].as_str().unwrap().to_owned(),
        );
    }
    assert_eq!(
        fixture.membership_reads.load(Ordering::SeqCst),
        cached_checks,
        "gateway ticket requests reuse already-primed membership cache before departure"
    );
    let tickets = Arc::new(tickets);
    let hub = Arc::new(crate::gateway::Hub::default());
    let serving = control.clone();
    let serving_hub = hub.clone();
    let serving_tickets = tickets.clone();
    let app = Router::new().route(
        "/ws/{actor}",
        get(
            move |Path(actor): Path<String>, upgrade: axum::extract::WebSocketUpgrade| {
                let control = serving.clone();
                let hub = serving_hub.clone();
                let tickets = serving_tickets.clone();
                async move {
                    let Some(token) = tickets.get(&actor) else {
                        return StatusCode::UNAUTHORIZED.into_response();
                    };
                    let grant = match control
                        .gateway_authorize("task", RUST_PROTOCOL, token, now())
                        .await
                    {
                        Ok(v) => v,
                        Err(e) => return e.into_response(),
                    };
                    let room = match hub.room(control, &grant).await {
                        Ok(v) => v,
                        Err(e) => return e.into_response(),
                    };
                    let permit = hub.permit().unwrap();
                    upgrade.on_upgrade(move |socket| async move {
                        room.serve(grant, socket, permit).await
                    })
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (mut member_socket, _) =
        tokio_tungstenite::connect_async(format!("ws://{address}/ws/actor-one"))
            .await
            .unwrap();
    let (mut admin_socket, _) =
        tokio_tungstenite::connect_async(format!("ws://{address}/ws/actor-two"))
            .await
            .unwrap();
    fixture.departed_member.store(true, Ordering::SeqCst);
    let body=serde_json::to_vec(&json!({"action":"member_removed","organization":{"id":81},"membership":{"user":{"id":42}}})).unwrap();
    let mut mac = Hmac::<Sha256>::new_from_slice(b"webhook-secret").unwrap();
    mac.update(&body);
    let signature = format!(
        "sha256={}",
        mac.finalize()
            .into_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let webhook = public_api
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/v1/cloud/github/webhook")
                .header("x-hub-signature-256", signature)
                .header("x-github-delivery", "departure-gateway-queued")
                .header("x-github-event", "organization")
                .body(axum::body::Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(webhook.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        independent.membership_revision(),
        0,
        "other process never receives in-memory invalidation"
    );
    let denied = control
        .gateway_authorize("task", RUST_PROTOCOL, &tickets["actor-one"], now())
        .await;
    assert!(
        fixture.membership_reads.load(Ordering::SeqCst) > cached_checks,
        "durable invalidation forces fresh GitHub membership HTTP despite another process's cached scope"
    );
    assert!(
        denied.is_err(),
        "old gateway ticket and fresh scope cache cannot outlive durable policy invalidation"
    );
    match tokio_tungstenite::connect_async(format!("ws://{address}/ws/actor-one")).await {
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
            assert_eq!(response.status(), StatusCode::FORBIDDEN)
        }
        _ => panic!("new departed-member gateway connection must fail before upgrade"),
    }
    let delivered = control
        .command_lease("task", "runtime-fixture", &lease_request, now())
        .await
        .unwrap();
    assert_eq!(delivered.leases.len(), 1);
    assert_eq!(delivered.leases[0].command.command_id, "admin-survives");
    let rejected = control
        .command_status("task", &admin, "pending-departure", false, now())
        .await
        .unwrap();
    assert_eq!(rejected["state"], "rejected");
    assert_eq!(rejected["everLeased"], false);
    assert_eq!(rejected["category"], "organization-access-revoked");
    // A departed member's Slack request is refused like any other of theirs.
    let rejected = control
        .command_status("task", &admin, "slack-pending-departure", false, now())
        .await
        .unwrap();
    assert_eq!(rejected["state"], "rejected");
    assert_eq!(rejected["category"], "organization-access-revoked");
    // The computer already did work and still has some: it stays up.
    let desired: String = sqlx::query_scalar(
        "SELECT desired_state FROM api_cloud_workspaces WHERE workspace_id='task'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(desired, "ready");
    assert_eq!(
        control
            .command_status("task", &admin, "before-departure", false, now())
            .await
            .unwrap(),
        retained,
        "departure never rewrites an actual historical receipt"
    );
    tokio::time::timeout(Duration::from_secs(7), async {
        while let Some(frame) = member_socket.next().await {
            if let Message::Close(Some(close)) = frame.unwrap() {
                assert_eq!(u16::from(close.code), 4102);
                return;
            }
        }
        panic!("departed gateway peer ended without authorization close");
    })
    .await
    .expect("live socket must be revoked by actual gateway supervisor");
    admin_socket
        .send(Message::Ping(vec![1, 2, 3].into()))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while let Some(frame) = admin_socket.next().await {
            match frame.unwrap() {
                Message::Pong(bytes) => {
                    assert_eq!(&bytes[..], &[1, 2, 3]);
                    return;
                }
                Message::Close(_) => panic!("unaffected administrator was revoked"),
                _ => {}
            }
        }
        panic!("administrator disconnected");
    })
    .await
    .unwrap();
    admin_socket.close(None).await.unwrap();
    server.abort();
    // Invariant: a computer whose first command, a Slack request, is refused
    // at delivery doesn't stay up or allocated with nothing to do. Model a
    // fresh Slack-started computer: no command ever reached it, and its only
    // one comes from the member who just left.
    sqlx::raw_sql("ALTER TABLE api_cloud_workspaces ADD COLUMN IF NOT EXISTS status_code text, ADD COLUMN IF NOT EXISTS revision bigint NOT NULL DEFAULT 0, ADD COLUMN IF NOT EXISTS updated_at bigint NOT NULL DEFAULT 0, ADD COLUMN IF NOT EXISTS next_action_at bigint")
        .execute(pool)
        .await
        .unwrap();
    sqlx::raw_sql(crate::runtime::lifecycle::MIGRATION)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM zuse_rust_mailbox_commands WHERE workspace_id='task'")
        .execute(pool)
        .await
        .unwrap();
    let mut refused = envelope("slack-first-refused");
    refused.actor = Some(
        commands::CommandActor::Slack {
            member: member.command_principal(),
        }
        .to_value(),
    );
    let refused = serde_json::to_value(&refused).unwrap();
    sqlx::query("INSERT INTO zuse_rust_mailbox_commands (workspace_id,command_id,workspace_sequence,revision,lane,fingerprint,envelope,envelope_bytes,state,accepted_at,updated_at) VALUES('task','slack-first-refused',1000,1000,'session:slack-first-refused',$1,$2,100,'accepted',$3,$3)")
        .bind(refused["fingerprint"].as_str())
        .bind(&refused)
        .bind(now())
        .execute(pool)
        .await
        .unwrap();
    assert!(
        control
            .command_lease("task", "runtime-fixture", &lease_request, now())
            .await
            .is_err(),
        "nothing is delivered from a released computer"
    );
    let rejected = control
        .command_status("task", &admin, "slack-first-refused", false, now())
        .await
        .unwrap();
    assert_eq!(rejected["state"], "rejected");
    assert_eq!(rejected["category"], "organization-access-revoked");
    let (state, desired, released): (String, String, bool) = sqlx::query_as(
        "SELECT state,desired_state,request_config ? 'rustRefusedLaunch' FROM api_cloud_workspaces WHERE workspace_id='task'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(
        (state.as_str(), desired.as_str(), released),
        ("pausing", "paused", true),
        "the refused launch's computer is released at once"
    );
    sqlx::raw_sql("DELETE FROM zuse_rust_lifecycle_operations WHERE workspace_id='task'; DELETE FROM zuse_rust_jobs WHERE resource_id='task'; DELETE FROM zuse_rust_mailbox_commands WHERE workspace_id='task'; UPDATE api_cloud_workspaces SET desired_state='ready' WHERE workspace_id='task'")
        .execute(pool)
        .await
        .unwrap();
    fixture.departed_member.store(false, Ordering::SeqCst);
    sqlx::raw_sql("DELETE FROM api_github_enrollments; DELETE FROM api_github_join_policies")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=$1,state='starting' WHERE workspace_id='task'").bind(original_config).execute(pool).await.unwrap();
}

/// A member's command as the server seals one that came from Slack: the
/// nested Slack sender as its actor.
/// A command in the computer's mailbox, sealed for `sender` as the server
/// seals one after its access check.
async fn sealed(
    pool: &PgPool,
    sender: &crate::access::Access,
    mut command: zuse_protocol::cloud_commands::CommandEnvelope,
) {
    command.actor = sender
        .command_principal()
        .map(|member| zuse_protocol::cloud_commands::CommandActor::Member(member).to_value());
    sqlx::query("INSERT INTO zuse_rust_mailboxes(workspace_id) VALUES('task') ON CONFLICT DO NOTHING")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("WITH next AS (UPDATE zuse_rust_mailboxes SET sequence=sequence+1,revision=revision+1 WHERE workspace_id='task' RETURNING sequence,revision) INSERT INTO zuse_rust_mailbox_commands(workspace_id,command_id,workspace_sequence,revision,lane,fingerprint,envelope,envelope_bytes,state,accepted_at,updated_at) SELECT 'task',$1,sequence,revision,$2,$3,$4,1,'accepted',$5,$5 FROM next")
        .bind(&command.command_id)
        .bind(format!("session:{}", command.session_id))
        .bind(&command.fingerprint)
        .bind(serde_json::to_value(&command).unwrap())
        .bind(now())
        .execute(pool)
        .await
        .unwrap();
}
async fn sent_from_slack(pool: &PgPool, member: &crate::access::Access, command: &str) {
    let actor = zuse_protocol::cloud_commands::CommandActor::Slack {
        member: member.command_principal(),
    }
    .to_value();
    sqlx::query("UPDATE zuse_rust_mailbox_commands SET envelope=jsonb_set(envelope,'{actor}',$2) WHERE workspace_id='task' AND command_id=$1")
        .bind(command)
        .bind(actor)
        .execute(pool)
        .await
        .unwrap();
}
