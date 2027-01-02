use super::*;
use crate::providers::boxd_wire as wire;
use axum::{
    Router,
    body::{Body, Bytes},
    extract::{Path, State},
    http::{HeaderMap, Response},
    routing::post,
};
use prost::Message;
use std::sync::{Arc, Mutex};
#[derive(Clone)]
struct Fixture {
    start: i64,
    end: i64,
    calls: Arc<Mutex<Vec<(String, i64, i64)>>>,
    /// Days the provider was asked about.
    days: Arc<Mutex<Vec<i64>>>,
}
fn frame(bytes: &[u8]) -> Vec<u8> {
    let mut r = vec![0];
    r.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    r.extend_from_slice(bytes);
    r
}
fn reply(message: impl Message) -> Response<Body> {
    let mut r = frame(&message.encode_to_vec());
    let mut trailer = frame(b"grpc-status: 0\r\n");
    trailer[0] = 128;
    r.extend(trailer);
    Response::builder()
        .header("content-type", "application/grpc-web+proto")
        .body(Body::from(r))
        .unwrap()
}
async fn token() -> axum::Json<Value> {
    axum::Json(json!({"token":"usage-token","expires_at":chrono::Utc::now().timestamp()+3600}))
}
fn usage(id: &str, cost: i64, complete: bool) -> wire::VmUsage {
    wire::VmUsage {
        vm_id: id.into(),
        vcpu: 4,
        memory_bytes: 16 * 1024 * 1024 * 1024,
        disk_bytes: 0,
        seconds: None,
        cost_micro: cost,
        complete,
    }
}
async fn rpc(
    State(f): State<Fixture>,
    Path(method): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    assert_eq!(headers["authorization"], "Bearer usage-token");
    assert_eq!(body[0], 0);
    assert_eq!(
        u32::from_be_bytes(body[1..5].try_into().unwrap()) as usize,
        body.len() - 5
    );
    if method == "GetOrgUsage" {
        let r = wire::OrgUsageRequest::decode(&body[5..]).unwrap();
        assert_eq!(r.org, "fixture-org");
        f.days.lock().unwrap().push(r.since * 1000);
        if r.since != f.start / 1000 {
            // Later days: a machine whose account has no billing period then.
            return reply(wire::OrgUsageResponse {
                org_id: "org".into(),
                org: "fixture-org".into(),
                period_start: r.since,
                period_end: r.until,
                currency: "usd".into(),
                total_cost_micro: 1,
                complete: true,
                vms: vec![usage("build-machine", 1, true)],
            });
        }
        assert_eq!(r.until, f.end / 1000);
        reply(wire::OrgUsageResponse {
            org_id: "org".into(),
            org: "fixture-org".into(),
            period_start: r.since,
            period_end: r.until,
            currency: "usd".into(),
            total_cost_micro: 200_000_000,
            complete: true,
            vms: vec![
                usage("machine-alice", 15_000_000, true),
                usage("retired-machine", 2_000_000, true),
                usage("build-machine", 3_000_000, true),
                usage("machine-bob", 999_000_000, true),
                usage("incomplete", 1, false),
                usage("unknown", 1, true),
                usage("manual-machine", 50_000_000, true),
                usage("cap-machine", 100_000_000, true),
                usage("legacy-machine", 1, true),
                usage("image-builder", 4_000_000, true),
                usage("image-verifier", 1_000_000, true),
                usage("deleted-machine", 2_000_000, true),
            ],
        })
    } else {
        assert_eq!(method, "GetVmUsage");
        let r = wire::VmUsageRequest::decode(&body[5..]).unwrap();
        assert_eq!(r.org, "fixture-org");
        f.calls
            .lock()
            .unwrap()
            .push((r.vm_id.clone(), r.since, r.until));
        let first = r.until == (f.start + (f.end - f.start) / 2) / 1000;
        let cost = match r.vm_id.as_str() {
            "machine-alice" => {
                if first {
                    10_000_000
                } else {
                    5_000_000
                }
            }
            "retired-machine" => 1_000_000,
            "build-machine" => {
                if first {
                    2_000_000
                } else {
                    1_000_000
                }
            }
            "manual-machine" => 50_000_000,
            "cap-machine" => 100_000_000,
            "image-builder" => 4_000_000,
            "image-verifier" => 1_000_000,
            "deleted-machine" => 2_000_000,
            _ => panic!("Unowned/incomplete/finalized resource read"),
        };
        reply(wire::VmUsageResponse {
            period_start: r.since,
            period_end: r.until,
            currency: "usd".into(),
            usage: Some(usage(&r.vm_id, cost, true)),
        })
    }
}
#[test]
fn closed_windows_and_original_financial_policy() {
    let start = 1700006400000;
    let w = windows(start, start + 30 * DAY + 3600000).unwrap();
    assert_eq!(w.len(), 30);
    assert_eq!(w[0], (start, start + DAY));
    assert_eq!(w.last().unwrap().1, start + 30 * DAY);
    assert!(w.windows(2).all(|p| p[0].1 == p[1].0));
    assert!(windows(start, start + 20 * 60_000).unwrap().is_empty());
    // A partial first day starts at the cutover.
    let mid = start + 3 * 3_600_000;
    assert_eq!(
        windows(mid, start + DAY + 3600000).unwrap(),
        [(mid, start + DAY)]
    );
    let p = json!({"included_provider_cost_micros":35_000_000,"markup_basis_points":500,"overage_cap_micros":25_000_000,"status":"active"});
    let d = deltas(&p, 30_000_000, 0, 10_000_000).unwrap();
    assert_eq!(
        d,
        vec![
            ("included-allowance", 5_000_000),
            ("overage-provider-cost", 5_000_000),
            ("overage-charge", 5_250_000),
            ("markup", 250_000),
            ("overshoot-absorbed", 0)
        ]
    );
    let mut cap = p.clone();
    cap["overage_cap_micros"] = json!(10_000_000);
    assert_eq!(deltas(&cap, 0, 0, 100_000_000).unwrap()[4].1, 58_250_000);
    cap["status"] = json!("manual");
    assert_eq!(
        deltas(&cap, 0, 0, 50_000_000).unwrap()[4],
        ("manual-entitlement-credit", 15_750_000)
    );
    assert!(
        segments(
            &[
                json!({"period_start":1,"period_end":5,"currency":"USD"}),
                json!({"period_start":4,"period_end":10,"currency":"USD"})
            ],
            1,
            10
        )
        .is_err()
    );
}
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn boxd_reports_settle_periods_old_machines_manual_caps_and_atomic_retries() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated database required");
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1" | "localhost" | "::1")
    ));
    let admin = sqlx::PgPool::connect(&url).await.unwrap();
    let schema = format!("settlement_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let copy = schema.clone();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(8)
        .after_connect(move |conn, _| {
            let schema = copy.clone();
            Box::pin(async move {
                sqlx::query(&format!("SET search_path={schema}"))
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    for sql in [
        include_str!("../../../tests/fixtures/legacy-catalog.sql"),
        include_str!("../../../tests/fixtures/settlement.sql"),
        crate::jobs::MIGRATION,
        include_str!("../../../migrations/0037_user_images.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    }
    let now = chrono::Utc::now().timestamp_millis();
    let end = (now - 30 * 60_000) / DAY * DAY;
    let start = end - DAY;
    let middle = start + DAY / 2;
    for (id, owner, begin, finish, status, cap) in [
        ("p-first", "user-alice", start, middle, "active", 25_000_000),
        ("p-second", "user-alice", middle, end, "active", 25_000_000),
        ("p-manual", "manual", start, end, "manual", 25_000_000),
        ("p-cap", "cap", start, end, "active", 10_000_000),
        ("p-imager", "user-imager", start, end, "active", 25_000_000),
    ] {
        sqlx::query("INSERT INTO api_cloud_billing_periods(period_id,account_id,billing_provider,provider_subscription_id,status,period_start,period_end,base_price_micros,included_provider_cost_micros,markup_basis_points,overage_cap_micros,created_at,updated_at) VALUES($1,$2,CASE $3::text WHEN 'manual' THEN 'manual' ELSE 'stripe' END,'sub-preserved',$3,$4,$5,40000000,35000000,500,$6,$4,$4)").bind(id).bind(owner).bind(status).bind(begin).bind(finish).bind(cap as i64).execute(&pool).await.unwrap();
    }
    sqlx::query("UPDATE api_cloud_workspaces SET created_at=$1")
        .bind(start + 1000)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql("UPDATE api_cloud_workspaces SET request_config='{\"providerConnectionId\":\"customer-key\"}' WHERE workspace_id='ws-bob'; INSERT INTO zuse_rust_control_owners VALUES('billing','user-alice','rust',1,0),('billing','manual','rust',1,0),('billing','cap','rust',1,0),('billing','user-imager','rust',1,0); INSERT INTO api_cloud_billing_ledger VALUES('original-cost','p-first','user-alice','provider-cost',30000000,'original','{}',1,1)").execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO api_cloud_project_builds VALUES('build-alice','user-alice','boxd','build-machine','{}',$1),('manual-build','manual','boxd','manual-machine','{}',$1),('cap-build','cap','boxd','cap-machine','{}',$1)").bind(start+1000).execute(&pool).await.unwrap();
    // An account machine image build: its builder and verifier machines.
    sqlx::query("INSERT INTO cloud_machine_images(image_id,owner_id,provider,reason,state,phase,recipe_revision,recipe_digest,identity_key,plan,resources,next_attempt_at,created_at,updated_at) VALUES($1,'user-imager','boxd','recipe','building','verify',1,$2,$2,'{\"frozen\":true}','{\"provider\":{\"builderId\":\"image-builder\",\"verifierId\":\"image-verifier\"}}',0,$3,$3)")
        .bind(format!("uimg_{}", "a".repeat(32))).bind("b".repeat(64)).bind(start + 1000).execute(&pool).await.unwrap();
    // A chat deleted the day it ran: its row no longer names its machine.
    sqlx::query("INSERT INTO api_cloud_workspaces(workspace_id,account_id,project_id,build_id,provider,runtime_state,chat_id,initial_session_id,branch,base_ref,state,desired_state,status_code,revision,created_at,updated_at,last_activity_at) VALUES('ws-deleted','user-imager','project','image','boxd','offline','chat-deleted','session-deleted','','','deleted','deleted','deleted',2,$1,$1,$1)")
        .bind(start + 1000).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO zuse_rust_machine_ledger VALUES('id:deleted-machine','ws-deleted','zuse_rust_provider_creates',$1)")
        .bind(start + 1000).execute(&pool).await.unwrap();
    for machine in ["retired-machine", "legacy-machine"] {
        sqlx::query("INSERT INTO api_cloud_runtime_observations VALUES('boxd',$1,$2)").bind(machine).bind(json!({"accountId":"user-alice","resourceKind":"workspace","resourceId":"ws-alice"})).execute(&pool).await.unwrap();
    }
    let legacy = format!("usage:legacy-machine:{start}:{end}");
    sqlx::query(
        "INSERT INTO api_provider_event_finalizations VALUES('boxd','historical-event',$1,$2,$3)",
    )
    .bind(legacy)
    .bind(now)
    .bind(now + DAY)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO api_cloud_billing_reservations VALUES('p-first','user-alice','workspace','ws-alice','boxd',1000000,$1,4,16384,$2,$1)").bind(start).bind(end).execute(&pool).await.unwrap();
    // Fail the second half of a build: the first half must roll back with it.
    sqlx::raw_sql("CREATE FUNCTION fail_build() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.resource_id='build-alice' AND NEW.period_id='p-second' THEN RAISE EXCEPTION 'fixture interrupted settlement'; END IF; RETURN NEW; END $$; CREATE TRIGGER fail_build BEFORE INSERT ON api_cloud_billing_usage FOR EACH ROW EXECUTE FUNCTION fail_build()").execute(&pool).await.unwrap();
    let fixture = Fixture {
        start,
        end,
        calls: Arc::new(Mutex::new(Vec::new())),
        days: Arc::default(),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = Router::new()
        .route("/token", post(token))
        .route("/boxd.api.v1.BoxdApi/{method}", post(rpc))
        .with_state(fixture.clone());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut provider = Boxd::new("key".into(), Some("fixture-org".into())).unwrap();
    provider.set_test_endpoint(format!("http://{address}"));
    let control = BillingControl::from_pool(
        pool.clone(),
        vec![
            "user-alice".into(),
            "user-bob".into(),
            "manual".into(),
            "cap".into(),
            "user-imager".into(),
        ],
    );
    let config = BoxdSettlementConfig {
        cutover_at_ms: start,
    };
    let first = control
        .settle_boxd_once(&provider, config, now, false)
        .await
        .unwrap();
    assert_eq!((first.settled, first.deferred), (7, 1));
    let partial: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM api_cloud_billing_usage WHERE resource_id='build-alice'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(partial, 0);
    sqlx::query("DROP TRIGGER fail_build ON api_cloud_billing_usage")
        .execute(&pool)
        .await
        .unwrap();
    let (a, b) = tokio::join!(
        control.settle_boxd_once(&provider, config, now, false),
        control.settle_boxd_once(&provider, config, now, false)
    );
    assert_eq!(a.unwrap().settled + b.unwrap().settled, 1);
    let costs:(i64,i64)=sqlx::query_as("SELECT (SELECT SUM(amount_micros)::bigint FROM api_cloud_billing_ledger WHERE period_id='p-first' AND kind='provider-cost'),(SELECT SUM(amount_cents)::bigint FROM api_cloud_billing_outbox WHERE period_id='p-first')").fetch_one(&pool).await.unwrap();
    assert_eq!(costs, (43_000_000, 840));
    let manual:i64=sqlx::query_scalar("SELECT SUM(amount_micros)::bigint FROM api_cloud_billing_ledger WHERE kind='manual-entitlement-credit'").fetch_one(&pool).await.unwrap();
    assert_eq!(manual, 15_750_000);
    let cap:i64=sqlx::query_scalar("SELECT SUM(amount_micros)::bigint FROM api_cloud_billing_ledger WHERE kind='overshoot-absorbed'").fetch_one(&pool).await.unwrap();
    assert_eq!(cap, 58_250_000);
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM api_cloud_billing_usage")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 11);
    let reservations: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM api_cloud_billing_reservations")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(reservations, 0);
    let telemetry:i64=sqlx::query_scalar("SELECT COUNT(*) FROM api_cloud_usage_outbox WHERE payload->'metadata'->>'billable'='false'").fetch_one(&pool).await.unwrap();
    assert_eq!(telemetry, 10, "nothing of a comped period is sent on");
    let comped: (i64, i64) = sqlx::query_as("SELECT (SELECT count(*) FROM api_cloud_billing_usage WHERE account_id='manual'),(SELECT count(*) FROM api_cloud_billing_outbox WHERE account_id='manual')")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        comped,
        (1, 0),
        "a comped period records its use and bills nobody"
    );
    // The image build's machines, and the deleted chat's.
    let images: Vec<(String, String, i64)> = sqlx::query_as("SELECT resource_kind,resource_id,provider_cost_micros FROM api_cloud_billing_usage WHERE account_id='user-imager' ORDER BY provider_cost_micros")
        .fetch_all(&pool)
        .await
        .unwrap();
    let image = format!("uimg_{}", "a".repeat(32));
    assert_eq!(
        images,
        [
            ("machine-image".to_owned(), image.clone(), 1_000_000),
            ("workspace".to_owned(), "ws-deleted".to_owned(), 2_000_000),
            ("machine-image".to_owned(), image, 4_000_000),
        ]
    );
    let calls = fixture.calls.lock().unwrap().len();
    let again = control
        .settle_boxd_once(&provider, config, now, false)
        .await
        .unwrap();
    assert_eq!((again.settled, again.deferred), (0, 0));
    assert_eq!(fixture.calls.lock().unwrap().len(), calls);
    assert!(
        fixture
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|(id, a, _)| id == "machine-alice" && *a == start / 1000)
    );
    // A day is asked about when it closes and once more when the next one
    // closes, then never again. One that no billing period covers stays open
    // for a month, without quick retries (EGRESS-12).
    let asked = |days: &Fixture| std::mem::take(&mut *days.days.lock().unwrap());
    asked(&fixture);
    let pass =
        |now: i64, newest_only: bool| control.settle_boxd_once(&provider, config, now, newest_only);
    // Counted from midday: in the half hour before a day closes, the oldest day
    // still waiting is already past the month.
    let midday = end + DAY / 2;
    // The first day still has a report the provider has not completed.
    let next = pass(midday + DAY, false).await.unwrap();
    assert_eq!(asked(&fixture), [start, end]);
    assert_eq!((next.settled, next.deferred), (0, 1));
    assert!(!next.latest_pending, "no period is no reason to ask again");
    assert!(next.errors[0].ends_with(NO_PERIOD));
    pass(midday + DAY, true).await.unwrap();
    assert_eq!(
        asked(&fixture),
        [end],
        "a retry asks about the newest day only"
    );
    // A month later both are given up; only the newer days are left.
    pass(midday + 32 * DAY, false).await.unwrap();
    assert_eq!(asked(&fixture).len(), 33);
    pass(midday + 32 * DAY, false).await.unwrap();
    let left = asked(&fixture);
    assert!(!left.contains(&start) && !left.contains(&end));
    assert_eq!(left.len(), 30);
    let original: String = sqlx::query_scalar(
        "SELECT provider_subscription_id FROM api_cloud_billing_periods WHERE period_id='p-first'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(original, "sub-preserved");
    server.abort();
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
