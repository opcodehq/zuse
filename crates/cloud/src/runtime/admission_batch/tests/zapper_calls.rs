//! A team Zapper's owner changes it through the server's relay: the call is
//! sealed into its computer's mailbox, the computer runs it and seals the
//! reply into its acknowledgment. A teammate may talk to the Zapper but is
//! refused anything that changes it. Real PG under the restricted role.
use super::asset_release::{WS, fixture_as};
use super::*;
use base64::Engine as _;
use zuse_protocol::{
    cloud_commands::{AcknowledgmentState, LeaseRequest, RuntimeAcknowledgment},
    control,
    zapper_relay::{self as relay, Call, Reply, Request},
};

const OWNER: &str = "organization:team";
const ZAPPER: &str = "team-bot";

/// Alice and Bob are both in the team.
struct Team;
#[async_trait::async_trait]
impl crate::auth::Identity for Team {
    async fn verify(&self, token: &str) -> Result<crate::auth::Principal, ApiError> {
        Ok(crate::auth::Principal {
            account_id: token.into(),
        })
    }
    async fn membership(
        &self,
        account: &str,
        organization: &str,
    ) -> Result<crate::auth::Membership, ApiError> {
        Ok(crate::auth::Membership {
            id: format!("m-{account}"),
            user_id: account.into(),
            organization_id: organization.into(),
            status: "active".into(),
            role: crate::auth::MembershipRole {
                slug: "member".into(),
            },
        })
    }
}

fn member(person: &str) -> crate::access::Access {
    crate::access::Access {
        actor: crate::auth::Principal {
            account_id: person.into(),
        },
        scope: crate::access::Scope::Organization {
            organization_id: "team".into(),
        },
        owner_id: OWNER.into(),
        membership: Some(crate::auth::Membership {
            id: format!("m-{person}"),
            user_id: person.into(),
            organization_id: "team".into(),
            status: "active".into(),
            role: crate::auth::MembershipRole {
                slug: "member".into(),
            },
        }),
    }
}

fn command(id: &str, action: Value) -> Value {
    json!({"commandId":id,"zapperId":ZAPPER,"action":action})
}

fn call(id: &str, method: &str, params: Value) -> Request {
    Request {
        command_id: id.into(),
        method: method.into(),
        params,
    }
}

/// What the computer does with a leased Zapper call: check it, run it (here:
/// echo what it was asked) and seal the reply into its acknowledgment.
async fn run_on_computer(
    control: &RuntimeControl,
    key: &zuse_cloud_runtime::mailbox::CommandKey,
    expected: &str,
    paged: Option<relay::Page>,
    now: i64,
) -> Call {
    let request = LeaseRequest {
        complete_swap_token: None,
        control_only: false,
        max_items: None,
        storage_incarnation_id: format!("disk:{WS}"),
        wait_ms: Some(0),
        after_revision: None,
    };
    let page = control
        .command_lease(WS, "runtime-fixture", &request, now)
        .await
        .unwrap();
    let lease = page
        .leases
        .into_iter()
        .find(|lease| lease.command.command_id == expected)
        .unwrap_or_else(|| panic!("{expected} was not delivered"));
    assert_eq!(lease.command.kind, relay::KIND);
    assert_eq!(lease.command.session_id, ZAPPER);
    // Attributed to the member who made the call.
    assert_eq!(
        lease.command.actor.as_ref().unwrap()["subject"],
        "user-alice"
    );
    let call: Call = serde_json::from_slice(&key.decrypt(&lease.command).unwrap()).unwrap();
    let reply = Reply {
        command_id: call.command_id.clone(),
        result: paged
            .is_none()
            .then(|| json!({"ran": call.method, "action": call.params["action"]})),
        error: None,
        page: paged,
    };
    let (iv, ciphertext) = key
        .encrypt(&lease.command, &serde_json::to_vec(&reply).unwrap())
        .unwrap();
    control
        .command_ack(
            WS,
            "runtime-fixture",
            &RuntimeAcknowledgment {
                command_id: lease.command.command_id.clone(),
                lease_token: lease.lease_token.clone(),
                fingerprint: lease.command.fingerprint.clone(),
                state: AcknowledgmentState::Applied,
                category: None,
                result_iv: Some(iv),
                result_ciphertext: Some(ciphertext),
            },
            now,
        )
        .await
        .unwrap();
    call
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn the_owner_changes_a_team_zapper_through_the_relay_and_a_teammate_is_refused() {
    let alice = member("user-alice");
    let bob = member("user-bob");
    let paid = format!(
        "ALTER TABLE api_cloud_billing_periods ADD COLUMN IF NOT EXISTS plan_id text;
         INSERT INTO api_entitlements(entitlement_id,account_id,kind,offer_id,provider,provider_subscription_id,status,period_start,paid_through,created_at,updated_at) VALUES('team-plan','{OWNER}','cloud-workspace','{offer}','polar','team-subscription','active',0,9000000000000,0,0);
         INSERT INTO api_cloud_billing_periods(period_id,account_id,provider_subscription_id,billing_provider,status,period_start,period_end,base_price_micros,included_provider_cost_micros,markup_basis_points,price_catalog_version,overage_cap_micros,created_at,updated_at,plan_id) VALUES('team-period','{OWNER}','team-subscription','polar','active',0,9000000000000,0,5000000,0,'fixture',0,0,0,'cloud');",
        offer = zuse_protocol::cloud_billing::plans::CLOUD_OFFER,
    );
    let zapper_computer = json!({
        "computerPurpose": zuse_protocol::zappers::COMPUTER_PURPOSE,
        "zapperLaunch": {"zapperId": ZAPPER},
        "rustActorId": "user-alice",
        "sharingPolicy": {"audience":"private","permission":"view","creatorSubject":"user-alice",
            "creatorMembershipId":"m-user-alice","grants":[],"revision":1},
    });
    let fixture = fixture_as(&[], &alice, zapper_computer, &paid).await;
    let (control, pool, now) = (fixture.control.clone(), fixture.pool.clone(), fixture.now);
    control
        .configure_scope_authority(std::sync::Arc::new(Team), None, vec!["team".into()])
        .unwrap();
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let master = crate::crypto::MasterKey::parse(&b64.encode([48u8; 32])).unwrap();
    let wrapped: String = sqlx::query_scalar(
        "SELECT wrapped_transcript_key FROM api_cloud_workspaces WHERE workspace_id=$1",
    )
    .bind(WS)
    .fetch_one(&pool)
    .await
    .unwrap();
    let key = zuse_cloud_runtime::mailbox::CommandKey::parse(
        &master.open_transcript_key(OWNER, WS, &wrapped).unwrap(),
    )
    .unwrap();

    // A computer whose runtime predates the relay is never sent a call.
    let refused = control
        .zapper_call_submit(
            WS,
            &alice,
            call(
                "too-early",
                control::ZAPPER_FILES,
                json!({"zapperId":ZAPPER}),
            ),
            now,
        )
        .await
        .unwrap_err();
    assert_ne!(refused.code, "zapper_owner_required");
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{runtimeBootstrapReceipt,capabilities}',$2) WHERE workspace_id=$1")
        .bind(WS)
        .bind(json!(["rust-session-commands-v1", zuse_protocol::cloud_task_commands::CAPABILITY, relay::CAPABILITY]))
        .execute(&pool)
        .await
        .unwrap();

    // The owner changes the Zapper's settings, pauses it and archives it.
    for (id, action) in [
        (
            "configure",
            json!({"type":"configure","config":{"name":"Team Bot","purpose":"Help the team"}}),
        ),
        ("pause", json!({"type":"setStatus","status":"paused"})),
        ("archive", json!({"type":"setStatus","status":"archived"})),
    ] {
        let mut params = command(id, action.clone());
        // Only the app's engine reads these; they never reach the computer.
        params["cloudWorkspaceId"] = json!(WS);
        params["_zapperActor"] = json!("coordinator");
        let accepted = control
            .zapper_call_submit(WS, &alice, call(id, control::ZAPPER_COMMAND, params), now)
            .await
            .unwrap();
        assert_eq!(accepted["commandId"], id);
        // Like a message, a call starts a fresh idle window, so the computer
        // is not put to sleep under it.
        let active: Option<i64> = sqlx::query_scalar(
            "SELECT last_activity_at FROM api_cloud_workspaces WHERE workspace_id=$1",
        )
        .bind(WS)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(active, Some(now), "{id} records activity");
        let pending = control.zapper_call_status(WS, &alice, id).await.unwrap();
        assert_ne!(pending["state"], "applied");
        let delivered = run_on_computer(&control, &key, id, None, now).await;
        assert_eq!(delivered.method, control::ZAPPER_COMMAND);
        assert!(delivered.params.get("cloudWorkspaceId").is_none());
        assert!(delivered.params.get("_zapperActor").is_none());
        let done = control.zapper_call_status(WS, &alice, id).await.unwrap();
        assert_eq!(done["state"], "applied", "{done}");
        assert_eq!(done["result"]["ran"], control::ZAPPER_COMMAND);
        assert_eq!(done["result"]["action"], action);
        // A call is no turn: no conversation is held for it.
        let executions: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND command_id=$2",
        )
        .bind(WS)
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(executions, 0);
    }
    // A result too large for one reply reaches the caller page by page.
    let page = relay::Page {
        offset: 0,
        total: 2 * relay::PAGE_BYTES,
        data: "e".repeat(relay::PAGE_BYTES * 4 / 3),
        next: Some("cursor:86016".into()),
    };
    control
        .zapper_call_submit(
            WS,
            &alice,
            call("events", control::ZAPPER_EVENTS, json!({"zapperId":ZAPPER})),
            now,
        )
        .await
        .unwrap();
    run_on_computer(&control, &key, "events", Some(page.clone()), now).await;
    let first = control
        .zapper_call_status(WS, &alice, "events")
        .await
        .unwrap();
    assert_eq!(first["state"], "applied", "{first}");
    assert_eq!(
        serde_json::from_value::<relay::Page>(first["page"].clone()).unwrap(),
        page
    );
    // Replaying an answered call is no new activity.
    sqlx::query("UPDATE api_cloud_workspaces SET last_activity_at=1 WHERE workspace_id=$1")
        .bind(WS)
        .execute(&pool)
        .await
        .unwrap();
    // Retrying the same call returns it; another under its identity is refused.
    assert_eq!(
        control
            .zapper_call_submit(
                WS,
                &alice,
                call(
                    "pause",
                    control::ZAPPER_COMMAND,
                    command("pause", json!({"type":"setStatus","status":"paused"}))
                ),
                now + 1,
            )
            .await
            .unwrap()["state"],
        "applied"
    );
    let active: Option<i64> = sqlx::query_scalar(
        "SELECT last_activity_at FROM api_cloud_workspaces WHERE workspace_id=$1",
    )
    .bind(WS)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(active, Some(1));
    assert!(
        control
            .zapper_call_submit(
                WS,
                &alice,
                call(
                    "pause",
                    control::ZAPPER_COMMAND,
                    command("pause", json!({"type":"setStatus","status":"active"}))
                ),
                now + 1,
            )
            .await
            .is_err()
    );

    // Bob may talk to the Zapper but not change, pause, archive or delete it.
    for (id, action) in [
        (
            "bob-configure",
            json!({"type":"configure","config":{"name":"Mine now","purpose":"Mine"}}),
        ),
        ("bob-pause", json!({"type":"setStatus","status":"paused"})),
        (
            "bob-archive",
            json!({"type":"setStatus","status":"archived"}),
        ),
        ("bob-delete", json!({"type":"delete"})),
    ] {
        let refused = control
            .zapper_call_submit(
                WS,
                &bob,
                call(id, control::ZAPPER_COMMAND, command(id, action)),
                now,
            )
            .await
            .unwrap_err();
        assert_eq!(refused.code, "zapper_owner_required");
    }
    let refused = control
        .zapper_call_submit(
            WS,
            &bob,
            call(
                "bob-automation",
                control::ZAPPER_AUTOMATIONS,
                json!({"zapperId":ZAPPER,"action":"delete","id":"nightly"}),
            ),
            now,
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, "zapper_owner_required");
    let mailbox: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND command_id LIKE 'bob-%'",
    )
    .bind(WS)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(mailbox, 0, "a refused call never reaches the computer");
    control
        .zapper_call_submit(
            WS,
            &bob,
            call(
                "bob-files",
                control::ZAPPER_FILES,
                json!({"zapperId":ZAPPER}),
            ),
            now,
        )
        .await
        .unwrap();
    // A call reaches only the computer's own Zapper, and only its maker reads it.
    assert_eq!(
        control
            .zapper_call_submit(
                WS,
                &alice,
                call(
                    "other",
                    control::ZAPPER_FILES,
                    json!({"zapperId":"other-bot"})
                ),
                now,
            )
            .await
            .unwrap_err()
            .code,
        "zapper_call_scope_mismatch"
    );
    assert_eq!(
        control
            .zapper_call_status(WS, &bob, "configure")
            .await
            .unwrap_err()
            .code,
        "zapper_call_not_found"
    );
    // Nobody can slip a Zapper call into the mailbox around this check.
    let mut forged = serde_json::from_value::<zuse_protocol::cloud_commands::CommandEnvelope>(
        sqlx::query_scalar::<_, Value>(
            "SELECT envelope FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND command_id='pause'",
        )
        .bind(WS)
        .fetch_one(&pool)
        .await
        .unwrap(),
    )
    .unwrap();
    forged.command_id = "forged".into();
    assert_eq!(
        control
            .command_enqueue(WS, &bob, forged, now)
            .await
            .unwrap_err()
            .code,
        "cloud_command_not_eligible"
    );
    fixture.close().await;
}
