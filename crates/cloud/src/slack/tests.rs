use super::*;
use crate::auth::Principal;
use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, Request, StatusCode},
};
use hmac::{Hmac, Mac};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

#[allow(dead_code)]
mod server_path;
const MENTION: &str = include_str!("../../tests/fixtures/slack/mention.json");
const DM: &str = include_str!("../../tests/fixtures/slack/dm.json");
const THREAD: &str = include_str!("../../tests/fixtures/slack/thread.json");
fn signed(body: &[u8], timestamp: i64) -> HeaderMap {
    let mut mac = Hmac::<Sha256>::new_from_slice(b"signing-fixture").unwrap();
    mac.update(format!("v0:{timestamp}:").as_bytes());
    mac.update(body);
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-slack-request-timestamp",
        timestamp.to_string().parse().unwrap(),
    );
    headers.insert(
        "x-slack-signature",
        format!("v0={:x}", mac.finalize().into_bytes())
            .parse()
            .unwrap(),
    );
    headers
}
#[test]
fn signatures_use_recorded_raw_bytes_and_five_minute_window() {
    for body in [MENTION, DM, THREAD] {
        let headers = signed(body.as_bytes(), 1793296800);
        assert!(http::verify("signing-fixture", &headers, body.as_bytes(), 1793297100).is_ok());
        assert!(http::verify("signing-fixture", &headers, body.as_bytes(), 1793297101).is_err());
        assert!(http::verify("signing-fixture", &headers, b"{}", 1793296800).is_err());
        assert!(http::verify("wrong-key", &headers, body.as_bytes(), 1793296800).is_err());
    }
}
#[derive(Clone)]
struct Identity;
#[async_trait::async_trait]
impl crate::auth::Identity for Identity {
    async fn verify(&self, token: &str) -> Result<Principal, ApiError> {
        if token != "bob" {
            return Err(ApiError::unauthorized("invalid_token"));
        }
        Ok(Principal {
            account_id: "user-bob".into(),
        })
    }
    async fn membership(
        &self,
        _account: &str,
        _org: &str,
    ) -> Result<crate::auth::Membership, ApiError> {
        Err(ApiError::forbidden("membership_revoked"))
    }
    async fn account_memberships(
        &self,
        _account: &str,
    ) -> Result<Vec<crate::auth::Membership>, ApiError> {
        Ok(vec![])
    }
}
async fn request(app: &Router, path: &str, body: Option<Value>) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .uri(path)
        .header("authorization", "Bearer bob");
    let data = if let Some(body) = body {
        request = request
            .method("POST")
            .header("content-type", "application/json");
        body.to_string()
    } else {
        String::new()
    };
    let response = app
        .clone()
        .oneshot(request.body(Body::from(data)).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 256 * 1024).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}
async fn fixture() -> (
    PgPool,
    PgPool,
    String,
    Slack,
    Arc<std::sync::Mutex<Vec<(String, Value)>>>,
) {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL")
        .expect("explicit localhost PostgreSQL URL required");
    assert!(
        reqwest::Url::parse(&url)
            .unwrap()
            .host_str()
            .is_some_and(|h| h == "127.0.0.1" || h == "localhost")
    );
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("slack_{}", uuid::Uuid::new_v4().simple());
    sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let search = format!("SET search_path TO {schema}");
    let pool = PgPoolOptions::new()
        .max_connections(6)
        .after_connect(move |connection, _| {
            let search = search.clone();
            Box::pin(async move {
                sqlx::query(&search).execute(&mut *connection).await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    for sql in [
        include_str!("../../tests/fixtures/legacy-catalog.sql"),
        crate::jobs::MIGRATION,
        crate::runtime::mailbox::MIGRATION,
        crate::runtime::allocation::MIGRATION,
        include_str!("../../tests/fixtures/creation.sql"),
        MIGRATION,
        LINKS_MIGRATION,
        include_str!("../../migrations/0092_zapper_snapshots.sql"),
        include_str!("../../migrations/0105_slack_cloud_zappers.sql"),
        include_str!("../../migrations/0106_slack_zapper_posts.sql"),
        include_str!("../../migrations/0108_slack_granted_scopes.sql"),
        include_str!("../../migrations/0109_slack_channel_zappers.sql"),
        include_str!("../../migrations/0110_discord_zappers.sql"),
        include_str!("../../migrations/0113_zapper_proactive_channels.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    }
    sqlx::raw_sql("ALTER TABLE api_cloud_projects ADD COLUMN repository_identity text DEFAULT 'github.com/example/repo',ADD COLUMN repository_url text DEFAULT 'https://github.com/example/repo',ADD COLUMN display_name text DEFAULT 'example/repo',ADD COLUMN default_branch text DEFAULT 'main'; UPDATE api_cloud_project_builds SET settings=settings||'{\"rustSlackVersion\":1}'::jsonb;").execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO api_cloud_billing_periods(period_id,account_id,status,period_start,period_end,included_provider_cost_micros,markup_basis_points,overage_cap_micros,provider_subscription_id) VALUES('period','user-bob','active',$1,$2,100000,500,50000,'subscription')").bind(now()-1000).bind(now()+86_400_000).execute(&pool).await.unwrap();
    let key = B64.encode([27; 32]);
    let signing = ed25519_dalek::SigningKey::from_bytes(&[26; 32]);
    let jwk = json!({"kty":"OKP","crv":"Ed25519","d":B64.encode([26;32]),"x":B64.encode(signing.verifying_key().as_bytes())});
    let runtime = crate::runtime::RuntimeControl::from_pool(
        pool.clone(),
        MasterKey::parse(&key).unwrap(),
        crate::tickets::TicketSigner::from_jwk(&jwk.to_string(), "https://api-rust.zuse.sh")
            .unwrap(),
    )
    .with_creation_accounts(vec!["user-bob".into(), "organization:org-team".into()]);
    let app = AppState {
        store: crate::store::Store::from_pool(pool.clone()),
        identity: Arc::new(Identity),
        organizations_enabled: true,
        runtime: Some(Arc::new(runtime)),
        gateway: Arc::new(crate::gateway::Hub::default()),
    };
    let calls = Arc::new(std::sync::Mutex::new(vec![]));
    let observed = calls.clone();
    let mock=Router::new().route("/{method}",axum::routing::get(mock_get).post(move|axum::extract::Path(method):axum::extract::Path<String>,bytes:axum::body::Bytes|{let calls=observed.clone();async move{
        let body:Value=serde_json::from_slice(&bytes).unwrap_or_else(|_|json!({"form":String::from_utf8_lossy(&bytes).to_string()}));
        let deleted=method=="chat.update" && body["ts"]=="deleted-reply";
        calls.lock().unwrap().push((method.clone(),body));
        axum::Json(if deleted {json!({"ok":false,"error":"message_not_found"})}else if method=="oauth.v2.access"{json!({"ok":true,"team":{"id":"T_WORKSPACE","name":"Engineering"},"authed_user":{"id":"U_ADA"},"bot_user_id":"U_ZUSE","access_token":"xoxb-test-only","scope":BOT_SCOPES.join(",")})}else{json!({"ok":true,"ts":"1793296801.000001"})})
    }}));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(listener, mock).await.unwrap();
    });
    let slack = Slack {
        app,
        pool: pool.clone(),
        locks: crate::db::session_lock::SessionLocks::shared(&pool),
        lock_key: Default::default(),
        master: Arc::new(MasterKey::parse(&key).unwrap()),
        config: Arc::new(Config {
            signing_secret: "signing-fixture".into(),
            client_id: "client".into(),
            client_secret: "secret".into(),
            redirect_uri: "https://api-rust.zuse.sh/slack/oauth/callback".into(),
        }),
        http: reqwest::Client::new(),
        api_origin: origin,
        retry_after: Arc::new(std::sync::atomic::AtomicI64::new(0)),
    };
    (admin, pool, schema, slack, calls)
}
async fn mock_get(
    axum::extract::Path(method): axum::extract::Path<String>,
    axum::extract::Query(query): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> axum::Json<Value> {
    axum::Json(match method.as_str() {
        // Everyone is a person in T_WORKSPACE except a bot, a guest and
        // someone from another team (Slack Connect).
        "users.info" => match query.get("user").map(String::as_str) {
            Some("U_DIOGO") => {
                json!({"ok":true,"user":{"id":"U_DIOGO","team_id":"T_WORKSPACE","profile":{"display_name":"Diogo"}}})
            }
            Some("U_ROBOT") => {
                json!({"ok":true,"user":{"id":"U_ROBOT","team_id":"T_WORKSPACE","is_bot":true,"profile":{"display_name":"Robot"}}})
            }
            Some("U_GUEST") => {
                json!({"ok":true,"user":{"id":"U_GUEST","team_id":"T_WORKSPACE","is_restricted":true,"profile":{"display_name":"Guest"}}})
            }
            Some("U_EXTERNAL") => {
                json!({"ok":true,"user":{"id":"U_EXTERNAL","team_id":"T_PARTNER","profile":{"display_name":"Partner"}}})
            }
            _ => {
                json!({"ok":true,"user":{"team_id":"T_WORKSPACE","profile":{"display_name":"Ada Lovelace"}}})
            }
        },
        "conversations.info" => {
            json!({"ok":true,"channel":{"name":"engineering","is_member":true,"is_private":false}})
        }
        "conversations.history" => {
            json!({"ok":true,"messages":[
                {"ts":"1793296900.000001","user":"U_SAM","text":"<@U_ADA> deploys are failing"},
                {"ts":"1793296801.000001","subtype":"bot_message","bot_id":"B_ZUSE","username":"Team Bot","text":"Posted earlier"},
                {"ts":"1793296700.000001","user":"U_SAM","text":"old news","reply_count":2,"latest_reply":"1793296750.000001"},
                {"ts":"1793296600.000001","subtype":"channel_join","user":"U_SAM","text":"joined"}]})
        }
        "conversations.members" => json!({"ok":true,"members":["U_SOMEONE"]}),
        // A thread where people also talk to each other.
        "conversations.replies" => {
            json!({"ok":true,"messages":[
                {"ts":"1793296801.000001","user":"U_ADA","text":"<@U_ZUSE> summarize the deploy"},
                {"ts":"1793296801.500001","user":"U_ZUSE","bot_id":"B_ZUSE","text":"On it"},
                {"ts":"1793296802.000001","user":"U_ADA","text":"<@U0CH5P4HC5C> brooooo"},
                {"ts":"1793296802.500001","user":"U_ADA","text":"plain words for Zuse"}]})
        }
        "conversations.list" => {
            json!({"ok":true,"channels":[{"id":"C_RANDOM","name":"random","is_private":false},{"id":"C_SECRET","name":"secret","is_private":true,"is_member":false},{"id":"C_ENGINEERING","name":"engineering","is_private":false}],"response_metadata":{"next_cursor":""}})
        }
        "chat.getPermalink" => {
            json!({"ok":true,"permalink":"https://example.slack.com/archives/C_ENGINEERING/p1"})
        }
        _ => json!({"ok":true}),
    })
}
async fn finish(admin: PgPool, pool: PgPool, schema: String) {
    pool.close().await;
    sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
async fn link(slack: &Slack) {
    sqlx::query("INSERT INTO zuse_rust_slack_installs(team_id,team_name,bot_user_id,credentials,generation) VALUES('T_WORKSPACE','Engineering','U_ZUSE',$1,'generation')").bind(slack.seal("slack-install:T_WORKSPACE",&json!({"token":"xoxb-test-only"})).unwrap()).execute(&slack.pool).await.unwrap();
    sqlx::query("UPDATE zuse_rust_slack_installs SET scope_owner='user-bob'")
        .execute(&slack.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO zuse_rust_slack_members VALUES('T_WORKSPACE','U_ADA','user-bob','user-bob',NULL,$1,'revision')").bind(json!({"projectId":"create-project","agent":"claude-code","model":"claude-sonnet-5"})).execute(&slack.pool).await.unwrap();
}
async fn ingress(slack: &Slack, body: &str) {
    let headers = signed(body.as_bytes(), now() / 1000);
    let mut builder = Request::post("/slack/events")
        .header("content-type", "application/json")
        .header("x-slack-retry-num", "1");
    *builder.headers_mut().unwrap() = headers;
    let response = slack
        .clone()
        .router()
        .oneshot(builder.body(Body::from(body.to_owned())).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}
async fn due(slack: &Slack) {
    sqlx::query("UPDATE zuse_rust_slack_jobs SET next_at=0 WHERE phase<>'done'")
        .execute(&slack.pool)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn slack_signed_retries_restart_create_one_run_and_preserve_source() {
    let (admin, pool, schema, mut slack, calls) = fixture().await;
    link(&slack).await;
    // Plain Zuse's status stays under the app's name even when the install
    // may customize it.
    grant_all_scopes(&slack).await;
    ingress(&slack, MENTION).await;
    ingress(&slack, MENTION).await;
    let mut duplicate: Value = serde_json::from_str(MENTION).unwrap();
    duplicate["event_id"] = json!("Ev_DUPLICATE_DELIVERY");
    ingress(&slack, &duplicate.to_string()).await;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM zuse_rust_slack_jobs")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
    for _ in 0..3 {
        due(&slack).await;
        slack.clone().work_once().await.unwrap();
    }
    // Simulate a crash after external enqueue but before recording the next phase.
    sqlx::query("UPDATE zuse_rust_slack_jobs SET phase='enqueue',next_at=0")
        .execute(&pool)
        .await
        .unwrap();
    slack.clone().work_once().await.unwrap();
    let counts:(i64,i64)=sqlx::query_as("SELECT (SELECT COUNT(*) FROM api_cloud_workspaces WHERE idempotency_key LIKE 'slack-thread:%'),(SELECT COUNT(*) FROM zuse_rust_mailbox_commands)").fetch_one(&pool).await.unwrap();
    assert_eq!(counts, (1, 1));
    let envelope: Value = sqlx::query_scalar("SELECT envelope FROM zuse_rust_mailbox_commands")
        .fetch_one(&pool)
        .await
        .unwrap();
    let envelope: zuse_protocol::cloud_commands::CommandEnvelope =
        serde_json::from_value(envelope).unwrap();
    let access = Access {
        actor: Principal {
            account_id: "user-bob".into(),
        },
        scope: crate::access::Scope::Personal,
        owner_id: "user-bob".into(),
        membership: None,
    };
    let data = slack
        .app
        .runtime
        .as_ref()
        .unwrap()
        .command_data_key(&envelope.workspace_id, &access)
        .await
        .unwrap();
    let key = zuse_cloud_runtime::mailbox::CommandKey::parse(data["encodedKey"].as_str().unwrap())
        .unwrap();
    let bytes = key.decrypt(&envelope).unwrap();
    let payload: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(payload["source"]["author"], "Ada Lovelace");
    assert_eq!(payload["source"]["channel"], "engineering");
    assert_eq!(payload["source"]["text"], "Fix the failing test");
    assert!(
        payload["text"]
            .as_str()
            .unwrap()
            .contains("Request from Slack")
    );
    let private: String = sqlx::query_scalar("SELECT payload FROM zuse_rust_slack_jobs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!private.contains("Fix the failing test"));
    assert!(
        !serde_json::to_string(
            &request(&slack.clone().router(), "/v1/cloud/slack", None)
                .await
                .1
        )
        .unwrap()
        .contains("xoxb")
    );
    sqlx::raw_sql(include_str!("../../tests/fixtures/transcript.sql"))
        .execute(&pool)
        .await
        .unwrap();
    publish_result(
        &mut slack,
        &envelope.workspace_id,
        &envelope.session_id,
        data["encodedKey"].as_str().unwrap(),
        "unrelated-message",
        1,
    )
    .await;
    due(&slack).await;
    slack.work_once().await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT phase FROM zuse_rust_slack_jobs")
            .fetch_one(&pool)
            .await
            .unwrap(),
        "poll",
        "Unrelated completed turns must not be delivered"
    );
    publish_result(
        &mut slack,
        &envelope.workspace_id,
        &envelope.session_id,
        data["encodedKey"].as_str().unwrap(),
        payload["clientMessageId"].as_str().unwrap(),
        2,
    )
    .await;
    due(&slack).await;
    slack.work_once().await.unwrap();
    due(&slack).await;
    slack.work_once().await.unwrap();
    // Received is a reaction and a loading status, not interim messages:
    // the only post in the thread is the result.
    {
        let calls = calls.lock().unwrap();
        let posts = calls
            .iter()
            .filter(|(method, _)| method == "chat.postMessage")
            .collect::<Vec<_>>();
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].1["text"], "Fixed the test.");
        let reactions = calls
            .iter()
            .filter(|(method, _)| method.starts_with("reactions."))
            .map(|(method, body)| (method.as_str(), body["name"].as_str().unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(
            reactions,
            [
                ("reactions.add", "eyes"),
                ("reactions.add", "white_check_mark"),
                ("reactions.remove", "eyes"),
            ]
        );
        assert!(
            calls
                .iter()
                .any(|(method, body)| method == "assistant.threads.setStatus"
                    && body["thread_ts"] == "1793296800.000100"
                    && !body["status"].as_str().unwrap().is_empty())
        );
        assert!(
            calls
                .iter()
                .filter(|(method, _)| method == "assistant.threads.setStatus")
                .all(|(_, body)| body.get("username").is_none() && body.get("icon_url").is_none()),
            "plain Zuse never overrides its name or icon"
        );
    }
    drop(slack);
    finish(admin, pool, schema).await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn slack_oauth_is_browser_bound_single_use_and_disconnect_is_member_scoped() {
    let (admin, pool, schema, slack, calls) = fixture().await;
    let app = slack.clone().router();
    let(status,begin)=request(&app,"/v1/cloud/slack/connect",Some(json!({"projectId":"create-project","agent":"claude-code","model":"claude-sonnet-5","workspaceId":"personal"}))).await;
    assert_eq!(status, StatusCode::OK, "{begin}");
    let url = reqwest::Url::parse(begin["url"].as_str().unwrap()).unwrap();
    let state = url
        .query_pairs()
        .find(|(k, _)| k == "state")
        .unwrap()
        .1
        .into_owned();
    let response = app
        .clone()
        .oneshot(
            Request::get(format!("/slack/oauth/start?state={state}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let page = response.headers().clone();
    let cookie = response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let html = String::from_utf8(
        to_bytes(response.into_body(), 65536)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(html.contains("user-bob"));
    assert!(html.contains("Choose Slack workspace"));
    // Send the Origin a browser would send for this page's own form POST
    // (Fetch: a `no-referrer` page posts `Origin: null`), not a hand-picked
    // one. With `no-referrer` every real Connect failed with
    // `slack_oauth_origin_mismatch` while this test still passed (#1008).
    let browser_origin = match page.get("referrer-policy").and_then(|v| v.to_str().ok()) {
        Some("no-referrer") => "null",
        _ => "https://api-rust.zuse.sh",
    };
    for origin in ["https://evil.example", browser_origin] {
        let response = app
            .clone()
            .oneshot(
                Request::post("/slack/oauth/authorize")
                    .header("origin", origin)
                    .header("cookie", &cookie)
                    .header("content-type", "application/x-www-form-urlencoded")
                    .body(Body::from(format!("state={state}")))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            if origin.contains("evil") {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::SEE_OTHER
            }
        );
        if response.status() == StatusCode::SEE_OTHER {
            // Browsers apply the page's CSP `form-action` to every redirect
            // after the submit; without Slack's origin there the POST was
            // blocked on its way to Slack (#1008).
            let target = reqwest::Url::parse(response.headers()["location"].to_str().unwrap())
                .unwrap()
                .origin()
                .ascii_serialization();
            let csp = page["content-security-policy"].to_str().unwrap();
            let form_action = csp
                .split(';')
                .map(str::trim)
                .find_map(|directive| directive.strip_prefix("form-action"))
                .expect("the connect page limits form targets");
            let sources: Vec<&str> = form_action.split_whitespace().collect();
            assert!(
                sources.contains(&"'self'") && sources.contains(&target.as_str()),
                "form-action {form_action:?} must allow this page and {target}"
            );
        }
    }
    let callback = format!("/slack/oauth/callback?state={state}&code=test-code");
    let response = app
        .clone()
        .oneshot(
            Request::get(&callback)
                .header("cookie", "zuse_slack=other-browser")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = app
        .clone()
        .oneshot(
            Request::get(&callback)
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let response = app
        .clone()
        .oneshot(
            Request::get(&callback)
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == "oauth.v2.access")
            .count(),
        1
    );
    {
        let calls = calls.lock().unwrap();
        let form = calls
            .iter()
            .find(|(method, _)| method == "oauth.v2.access")
            .unwrap()
            .1["form"]
            .as_str()
            .unwrap();
        assert!(form.contains("client_id=client"));
        assert!(form.contains("client_secret=secret"));
        assert!(form.contains("code=test-code"));
    }
    // Finishing Slack sign-in in a browser links nothing by itself.
    let (_, listed) = request(&app, "/v1/cloud/slack", None).await;
    assert_eq!(listed["connections"], json!([]));
    assert_eq!(listed["pending"][0]["teamName"], "Engineering");
    assert_eq!(listed["pending"][0]["slackUserId"], "U_ADA");
    assert_eq!(listed["pending"][0]["slackUserName"], "Ada Lovelace");
    let pending = listed["pending"][0]["pendingId"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, _) = request(
        &app,
        "/v1/cloud/slack/confirm",
        Some(json!({"pendingId":"forged","accept":true})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, confirmed) = request(
        &app,
        "/v1/cloud/slack/confirm",
        Some(json!({"pendingId":pending,"accept":true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{confirmed}");
    assert_eq!(confirmed["confirmed"], true);
    // Single use: the same confirmation cannot be replayed.
    let (status, _) = request(
        &app,
        "/v1/cloud/slack/confirm",
        Some(json!({"pendingId":pending,"accept":true})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, listed) = request(&app, "/v1/cloud/slack", None).await;
    assert_eq!(listed["connections"][0]["teamName"], "Engineering");
    assert_eq!(listed["pending"], json!([]));
    assert!(!listed.to_string().contains("xoxb"));
    assert_eq!(listed["workspaces"][0]["id"], "personal");
    // Settings change in place: new threads use them, the link stays.
    let (status, updated) = request(
        &app,
        "/v1/cloud/slack/update",
        Some(json!({"projectId":"create-project","agent":"claude-code","model":""})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{updated}");
    let (status, updated) = request(
        &app,
        "/v1/cloud/slack/update",
        Some(json!({"projectId":"create-project","agent":"claude-code","model":"claude-sonnet-5","workspaceId":"personal"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["updated"], 1);
    let (status, _) = request(
        &app,
        "/v1/cloud/slack/update",
        Some(
            json!({"projectId":"private-project","agent":"claude-code","model":"claude-sonnet-5"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    sqlx::query("INSERT INTO zuse_rust_slack_members(team_id,user_id,account_id,actor_id,organization_id,settings,revision) SELECT team_id,'U_OTHER','other-account','other-account',organization_id,settings,'other-revision' FROM zuse_rust_slack_members WHERE user_id='U_ADA'")
        .execute(&pool).await.unwrap();
    let (status, _) = request(
        &app,
        "/v1/cloud/slack/disconnect",
        Some(json!({"teamId":"T_WORKSPACE","slackUserId":"U_ADA"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        request(&app, "/v1/cloud/slack", None).await.1["connections"],
        json!([])
    );
    let remaining: (i64, i64) = sqlx::query_as("SELECT (SELECT COUNT(*) FROM zuse_rust_slack_members WHERE user_id='U_OTHER'),(SELECT COUNT(*) FROM zuse_rust_slack_installs)")
        .fetch_one(&pool).await.unwrap();
    assert_eq!(remaining, (1, 1));
    drop(app);
    drop(slack);
    finish(admin, pool, schema).await;
}

/// Drive a Slack sign-in from Connect to Slack's callback in one browser and
/// return the callback's status and page.
async fn sign_in(app: &Router, settings: Value) -> (StatusCode, String) {
    let (status, begin) = request(app, "/v1/cloud/slack/connect", Some(settings)).await;
    assert_eq!(status, StatusCode::OK, "{begin}");
    let url = reqwest::Url::parse(begin["url"].as_str().unwrap()).unwrap();
    let state = url
        .query_pairs()
        .find(|(k, _)| k == "state")
        .unwrap()
        .1
        .into_owned();
    let response = app
        .clone()
        .oneshot(
            Request::get(format!("/slack/oauth/start?state={state}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let cookie = response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let response = app
        .clone()
        .oneshot(
            Request::post("/slack/oauth/authorize")
                .header("origin", "https://api-rust.zuse.sh")
                .header("cookie", &cookie)
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from(format!("state={state}")))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let location = response.headers()["location"].to_str().unwrap().to_owned();
    let asked = reqwest::Url::parse(&location)
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == "scope")
        .unwrap()
        .1
        .into_owned();
    assert_eq!(asked, BOT_SCOPES.join(","));
    let response = app
        .clone()
        .oneshot(
            Request::get(format!(
                "/slack/oauth/callback?state={state}&code=test-code"
            ))
            .header("cookie", &cookie)
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let html = to_bytes(response.into_body(), 65536).await.unwrap();
    (status, String::from_utf8(html.to_vec()).unwrap())
}

#[test]
fn missing_scopes_compare_against_the_one_required_list() {
    assert_eq!(missing_scopes(None), BOT_SCOPES.to_vec());
    assert!(missing_scopes(Some(&BOT_SCOPES.join(","))).is_empty());
    let old = BOT_SCOPES
        .iter()
        .filter(|s| **s != "reactions:write")
        .copied()
        .collect::<Vec<_>>()
        .join(", ");
    assert_eq!(missing_scopes(Some(&old)), vec!["reactions:write"]);
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn reconnect_records_scopes_and_keeps_the_link_without_a_confirmation() {
    let (admin, pool, schema, slack, _) = fixture().await;
    let app = slack.clone().router();
    // Linked before scopes were recorded, with settings of its own.
    link(&slack).await;
    sqlx::query(
        "UPDATE zuse_rust_slack_members SET settings=settings||'{\"model\":\"kept-model\"}'::jsonb",
    )
    .execute(&pool)
    .await
    .unwrap();
    let (_, listed) = request(&app, "/v1/cloud/slack", None).await;
    assert_eq!(listed["connections"][0]["needsReconnect"], true);
    assert_eq!(
        listed["connections"][0]["missingScopes"]
            .as_array()
            .unwrap()
            .len(),
        BOT_SCOPES.len()
    );
    // Reconnect while connected: the same Connect, no Disconnect first.
    let (status, html) = sign_in(
        &app,
        json!({"projectId":"create-project","agent":"claude-code","model":"claude-sonnet-5","workspaceId":"personal"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains("Slack reconnected"), "{html}");
    let (_, listed) = request(&app, "/v1/cloud/slack", None).await;
    assert_eq!(listed["pending"], json!([]), "{listed}");
    assert_eq!(listed["connections"].as_array().unwrap().len(), 1);
    assert_eq!(listed["connections"][0]["needsReconnect"], false);
    assert_eq!(listed["connections"][0]["missingScopes"], json!([]));
    assert_eq!(listed["connections"][0]["model"], "kept-model");
    let (members, installs, revision, generation, granted): (i64, i64, String, String, String) = sqlx::query_as("SELECT (SELECT count(*) FROM zuse_rust_slack_members),(SELECT count(*) FROM zuse_rust_slack_installs),(SELECT revision FROM zuse_rust_slack_members),(SELECT generation FROM zuse_rust_slack_installs),(SELECT granted_scopes FROM zuse_rust_slack_installs)")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!((members, installs), (1, 1));
    // Threads in flight keep matching the member and the install.
    assert_eq!(
        (revision.as_str(), generation.as_str()),
        ("revision", "generation")
    );
    assert_eq!(granted, BOT_SCOPES.join(","));
    // An older install that lacks one scope asks again.
    sqlx::query("UPDATE zuse_rust_slack_installs SET granted_scopes=replace(granted_scopes,',reactions:write','')")
        .execute(&pool)
        .await
        .unwrap();
    let (_, listed) = request(&app, "/v1/cloud/slack", None).await;
    assert_eq!(listed["connections"][0]["needsReconnect"], true);
    assert_eq!(
        listed["connections"][0]["missingScopes"],
        json!(["reactions:write"])
    );
    drop(app);
    drop(slack);
    finish(admin, pool, schema).await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_new_slack_user_still_waits_for_confirmation_and_repeats_do_not_pile_up() {
    let (admin, pool, schema, slack, _) = fixture().await;
    let app = slack.clone().router();
    let settings = json!({"projectId":"create-project","agent":"claude-code","model":"claude-sonnet-5","workspaceId":"personal"});
    for _ in 0..2 {
        let (status, html) = sign_in(&app, settings.clone()).await;
        assert_eq!(status, StatusCode::OK);
        assert!(html.contains("Confirm in Zuse"), "{html}");
    }
    let (_, listed) = request(&app, "/v1/cloud/slack", None).await;
    assert_eq!(listed["connections"], json!([]));
    assert_eq!(listed["pending"].as_array().unwrap().len(), 1, "{listed}");
    let granted: Option<String> =
        sqlx::query_scalar("SELECT granted_scopes FROM zuse_rust_slack_installs")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(granted, Some(BOT_SCOPES.join(",")));
    // Slack's own reinstall arrives with no sign-in Zuse started.
    let response = app
        .clone()
        .oneshot(
            Request::get("/slack/oauth/callback?code=from-slack-app-page")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.headers().get("set-cookie").is_none());
    let html = to_bytes(response.into_body(), 65536).await.unwrap();
    let html = String::from_utf8(html.to_vec()).unwrap();
    assert!(html.contains("Reconnect"), "{html}");
    drop(app);
    drop(slack);
    finish(admin, pool, schema).await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn slack_connection_rejects_unprepared_models_expiry_and_forged_scope() {
    let (admin, pool, schema, slack, _) = fixture().await;
    let app = slack.clone().router();
    assert_eq!(
        request(
            &app,
            "/v1/cloud/slack/connect",
            Some(json!({"projectId":"create-project","agent":"mock","model":"fake"}))
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(request(&app,"/v1/cloud/slack/connect",Some(json!({"projectId":"private-project","agent":"claude-code","model":"claude-sonnet-5"}))).await.0,StatusCode::CONFLICT);
    assert_eq!(request(&app,"/v1/cloud/slack/connect",Some(json!({"projectId":"create-project","agent":"claude-code","model":"claude-sonnet-5","workspaceId":"organization:forged"}))).await.0,StatusCode::FORBIDDEN);
    sqlx::query("UPDATE api_cloud_project_builds SET settings=settings-'rustSlackVersion'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(request(&app,"/v1/cloud/slack/connect",Some(json!({"projectId":"create-project","agent":"claude-code","model":"claude-sonnet-5"}))).await.0,StatusCode::CONFLICT);
    sqlx::query("INSERT INTO zuse_rust_slack_oauth(state_hash,browser_hash,payload,expires_at)VALUES($1,'','expired',0)").bind(hash("expired")).execute(&pool).await.unwrap();
    let response = app
        .clone()
        .oneshot(
            Request::get("/slack/oauth/start?state=expired")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = app
        .clone()
        .oneshot(Request::get("/v1/cloud/slack").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    drop(app);
    drop(slack);
    finish(admin, pool, schema).await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn slack_followups_reuse_the_thread_and_account_changes_cannot_take_it_over() {
    let (admin, pool, schema, slack, calls) = fixture().await;
    link(&slack).await;
    ingress(&slack, MENTION).await;
    for _ in 0..3 {
        due(&slack).await;
        slack.work_once().await.unwrap();
    }
    sqlx::query("UPDATE zuse_rust_slack_jobs SET phase='done'")
        .execute(&pool)
        .await
        .unwrap();
    ingress(&slack, THREAD).await;
    for _ in 0..3 {
        due(&slack).await;
        slack.work_once().await.unwrap();
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM zuse_rust_slack_threads")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM zuse_rust_mailbox_commands")
            .fetch_one(&pool)
            .await
            .unwrap(),
        2
    );
    sqlx::raw_sql("UPDATE zuse_rust_slack_jobs SET phase='done';UPDATE zuse_rust_slack_members SET account_id='different-account',actor_id='different-account'").execute(&pool).await.unwrap();
    let mut other: Value = serde_json::from_str(THREAD).unwrap();
    other["event_id"] = json!("Ev_OTHER");
    other["event"]["ts"] = json!("1793296910.000400");
    ingress(&slack, &other.to_string()).await;
    due(&slack).await;
    assert!(slack.work_once().await.unwrap());
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT phase FROM zuse_rust_slack_jobs WHERE event_id='Ev_OTHER'"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        "done"
    );
    assert!(calls.lock().unwrap().iter().any(|(_, body)| {
        body["text"]
            .as_str()
            .unwrap_or_default()
            .contains("Connect your Slack account")
    }));
    due(&slack).await;
    assert!(!slack.work_once().await.unwrap());

    // Even if the installation and member agree on a new tenant, the existing
    // thread remains bound to the account and actor that created it.
    sqlx::query("UPDATE zuse_rust_slack_installs SET scope_owner='different-account'")
        .execute(&pool)
        .await
        .unwrap();
    other["event_id"] = json!("Ev_REBOUND");
    other["event"]["ts"] = json!("1793296911.000500");
    ingress(&slack, &other.to_string()).await;
    due(&slack).await;
    assert!(slack.work_once().await.unwrap());
    due(&slack).await;
    assert_eq!(
        slack.work_once().await.unwrap_err().code,
        "slack_thread_account_mismatch"
    );
    assert_eq!(
        sqlx::query_as::<_, (String, String)>(
            "SELECT account_id,actor_id FROM zuse_rust_slack_threads"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        ("user-bob".into(), "user-bob".into())
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM zuse_rust_mailbox_commands")
            .fetch_one(&pool)
            .await
            .unwrap(),
        2
    );
    drop(slack);
    finish(admin, pool, schema).await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn slack_bad_signatures_and_unknown_members_never_start_runs() {
    let (admin, pool, schema, slack, calls) = fixture().await;
    link(&slack).await;
    let response = slack
        .clone()
        .router()
        .oneshot(
            Request::post("/slack/events")
                .body(Body::from(MENTION))
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(response.status().is_client_error());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM zuse_rust_slack_jobs")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    let mut event: Value = serde_json::from_str(MENTION).unwrap();
    event["event"]["user"] = json!("U_UNKNOWN");
    ingress(&slack, &event.to_string()).await;
    slack.work_once().await.unwrap();
    assert!(calls.lock().unwrap().iter().any(|(_, body)| {
        body["text"]
            .as_str()
            .unwrap_or_default()
            .contains("Connect your Slack account")
    }));
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM zuse_rust_mailbox_commands")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    drop(slack);
    finish(admin, pool, schema).await;
}

struct OneObject {
    key: String,
    bytes: Vec<u8>,
}
#[async_trait::async_trait]
impl crate::objects::Objects for OneObject {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, ApiError> {
        Ok((key == self.key).then(|| self.bytes.clone()))
    }
    async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), ApiError> {
        assert_eq!(key, self.key);
        assert_eq!(bytes, self.bytes);
        Ok(())
    }
}
async fn publish_result(
    slack: &mut Slack,
    workspace: &str,
    session: &str,
    key: &str,
    message: &str,
    version: i64,
) {
    let mut results = serde_json::Map::new();
    results.insert(
        message.into(),
        json!({"completedAt":now(),"text":"Fixed the test.","status":"completed"}),
    );
    publish_head(slack, workspace, session, key, version, json!([]), results).await;
}
async fn publish_head(
    slack: &mut Slack,
    workspace: &str,
    session: &str,
    key: &str,
    version: i64,
    transcript: Value,
    results: serde_json::Map<String, Value>,
) {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
    let cursor = zuse_cloud_projection::Cursor {
        epoch: "slack-epoch".into(),
        version,
    };
    let head:zuse_cloud_projection::Head=serde_json::from_value(json!({"schemaVersion":1,"payloadFormat":zuse_cloud_projection::FORMAT,"workspaceId":workspace,"sessionId":session,"runtimeGeneration":1,"cursor":cursor,"chat":{"id":session,"deviceId":"runtime","archived":false,"createdAt":"2026-10-29T00:00:00Z"},"conversations":[],"transcript":{"reset":transcript},"queue":[],"queuePaused":false,"olderMessageSequence":null,"slackResults":results})).unwrap();
    let key = zuse_cloud_projection::TranscriptKey::parse(key).unwrap();
    let upload = key.seal(workspace, session, &cursor, None, &head).unwrap();
    let object = crate::transcript::formatted_key(workspace, session, 1, &cursor, None, true);
    sqlx::query("INSERT INTO api_cloud_transcript_checkpoints VALUES($1,$2,1,$3,$4,$5,$6,$7,$8) ON CONFLICT(workspace_id,session_id) DO UPDATE SET stream_version=EXCLUDED.stream_version,object_key=EXCLUDED.object_key,ciphertext_sha256=EXCLUDED.ciphertext_sha256,ciphertext_bytes=EXCLUDED.ciphertext_bytes").bind(workspace).bind(session).bind(&cursor.epoch).bind(version).bind(&object).bind(&upload.ciphertext_sha256).bind(upload.ciphertext.len() as i64).bind(now()).execute(&slack.pool).await.unwrap();
    slack.app.store = slack.app.store.clone().with_transcripts(
        Arc::new(OneObject {
            key: object,
            bytes: upload.ciphertext.into_bytes(),
        }),
        MasterKey::parse(&B64.encode([27; 32])).unwrap(),
    );
}

/// A thread reply in #engineering under the [`MENTION`] that started a task.
fn task_reply(user: &str, text: &str, ts: &str, event_id: &str) -> String {
    json!({"team_id":"T_WORKSPACE","api_app_id":"A_ZUSE","type":"event_callback","event_id":event_id,"event_time":1793296900,"event":{"type":"message","channel_type":"channel","user":user,"text":text,"ts":ts,"thread_ts":"1793296800.000100","channel":"C_ENGINEERING","event_ts":ts}}).to_string()
}
async fn jobs(slack: &Slack) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM zuse_rust_slack_jobs")
        .fetch_one(&slack.pool)
        .await
        .unwrap()
}
/// Run only `event`'s job, leaving others (a polling task) waiting.
async fn step(slack: &Slack, event: &str) {
    sqlx::query("UPDATE zuse_rust_slack_jobs SET next_at=CASE WHEN event_id=$1 THEN 0 ELSE $2 END WHERE phase<>'done'")
        .bind(event)
        .bind(now() + 3_600_000)
        .execute(&slack.pool)
        .await
        .unwrap();
    slack.work_once().await.unwrap();
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn unmentioned_replies_continue_a_task_thread_only_for_its_member() {
    let (admin, pool, schema, slack, _) = fixture().await;
    link(&slack).await;
    // Before a task owns the thread, an unmentioned reply is just chat.
    ingress(
        &slack,
        &task_reply("U_ADA", "any luck?", "1793296850.000001", "Ev_EARLY"),
    )
    .await;
    assert_eq!(jobs(&slack).await, 0);
    ingress(&slack, MENTION).await;
    for _ in 0..3 {
        step(&slack, "Ev_MENTION").await;
    }
    assert_eq!(jobs(&slack).await, 1);

    ingress(
        &slack,
        &task_reply(
            "U_ADA",
            "Also update the docs",
            "1793296901.000001",
            "Ev_PLAIN",
        ),
    )
    .await;
    assert_eq!(
        jobs(&slack).await,
        2,
        "the member who started it continues without a mention"
    );
    // A mention arrives again as `app_mention`; the message copy is not a second request.
    ingress(
        &slack,
        &task_reply(
            "U_ADA",
            "<@U_ZUSE> and the changelog",
            "1793296902.000001",
            "Ev_COPY",
        ),
    )
    .await;
    // Someone else's side conversation in the thread stays theirs.
    ingress(
        &slack,
        &task_reply("U_SAM", "nice", "1793296903.000001", "Ev_SAM"),
    )
    .await;
    // Edits and other message subtypes are not requests.
    let mut edited: Value =
        serde_json::from_str(&task_reply("U_ADA", "typo", "1793296904.000001", "Ev_EDIT")).unwrap();
    edited["event"]["subtype"] = json!("message_changed");
    ingress(&slack, &edited.to_string()).await;
    assert_eq!(jobs(&slack).await, 2);

    for _ in 0..3 {
        step(&slack, "Ev_PLAIN").await;
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM zuse_rust_mailbox_commands")
            .fetch_one(&pool)
            .await
            .unwrap(),
        2
    );
    drop(slack);
    finish(admin, pool, schema).await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn chats_that_take_server_commands_get_slack_requests_as_task_commands() {
    let (admin, pool, schema, slack, calls) = fixture().await;
    link(&slack).await;
    ingress(&slack, MENTION).await;
    for _ in 0..3 {
        step(&slack, "Ev_MENTION").await;
    }
    let workspace: String = sqlx::query_scalar("SELECT workspace_id FROM zuse_rust_slack_threads")
        .fetch_one(&pool)
        .await
        .unwrap();
    // A credit task's chat takes commands through the server, not its mailbox.
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=request_config||jsonb_build_object('commandDeliveryMode',$2::text,'rustCommandAdmissionVersion',$3::int,'rustCommandMailboxEnabled',true,'runtimeRpcProtocol',$4::text) WHERE workspace_id=$1")
        .bind(&workspace)
        .bind(zuse_protocol::cloud_task_commands::MODE)
        .bind(zuse_protocol::cloud_task_commands::VERSION as i32)
        .bind(zuse_protocol::cloud_gateway::RUST_RPC)
        .execute(&pool)
        .await
        .unwrap();
    assert!(slack.server_commands(&workspace).await.unwrap());
    let before = calls.lock().unwrap().len();
    ingress(
        &slack,
        &task_reply(
            "U_ADA",
            "Also update the docs",
            "1793296901.000001",
            "Ev_PLAIN",
        ),
    )
    .await;
    step(&slack, "Ev_PLAIN").await;
    step(&slack, "Ev_PLAIN").await;
    sqlx::query("UPDATE zuse_rust_slack_jobs SET next_at=0 WHERE event_id='Ev_PLAIN'")
        .execute(&pool)
        .await
        .unwrap();
    // This fixture has no task-command tables: reaching admission (rather
    // than the mailbox's `server_command_admission_required`) is the route.
    assert_eq!(
        slack.work_once().await.unwrap_err().code,
        "cloud_task_command_schema_not_ready"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM zuse_rust_mailbox_commands")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1,
        "only the first request went through the mailbox"
    );
    assert!(
        !calls.lock().unwrap()[before..]
            .iter()
            .any(|(method, body)| method == "chat.postMessage"
                && body["text"]
                    .as_str()
                    .unwrap_or("")
                    .contains("could not continue")),
        "an unavailable admission retries quietly instead of failing the task"
    );
    drop(slack);
    finish(admin, pool, schema).await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_agent_question_is_asked_in_the_thread_and_the_reply_answers_it() {
    let (admin, pool, schema, mut slack, calls) = fixture().await;
    link(&slack).await;
    ingress(&slack, MENTION).await;
    for _ in 0..3 {
        step(&slack, "Ev_MENTION").await;
    }
    let (workspace, session): (String, String) =
        sqlx::query_as("SELECT workspace_id,session_id FROM zuse_rust_slack_threads")
            .fetch_one(&pool)
            .await
            .unwrap();
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=request_config||'{\"rustSessionCommandVersion\":1}'::jsonb WHERE workspace_id=$1")
        .bind(&workspace)
        .execute(&pool)
        .await
        .unwrap();
    let access = Access {
        actor: Principal {
            account_id: "user-bob".into(),
        },
        scope: crate::access::Scope::Personal,
        owner_id: "user-bob".into(),
        membership: None,
    };
    let runtime = slack.app.runtime.clone().unwrap();
    let data = runtime.command_data_key(&workspace, &access).await.unwrap();
    let encoded = data["encodedKey"].as_str().unwrap().to_owned();
    sqlx::raw_sql(include_str!("../../tests/fixtures/transcript.sql"))
        .execute(&pool)
        .await
        .unwrap();
    let message = format!("slack-{}-message", hash("T_WORKSPACE:Ev_MENTION"));
    let question = json!({"kind":"input","id":"in-req-1","requestId":"req-1","resolved":false,"questions":[{"id":"q1","header":"Database","question":"Which database should the test use?","options":["Postgres","SQLite"]}]});
    publish_head(
        &mut slack,
        &workspace,
        &session,
        &encoded,
        1,
        json!([
            {"id":message,"role":"user","parts":[],"createdAt":1,"deviceId":"runtime"},
            {"id":"reply","role":"assistant","parts":[question],"createdAt":2,"deviceId":"runtime"}
        ]),
        Default::default(),
    )
    .await;
    let posts = |calls: &Arc<std::sync::Mutex<Vec<(String, Value)>>>| {
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(method, _)| method == "chat.postMessage")
            .map(|(_, body)| body["text"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    step(&slack, "Ev_MENTION").await;
    step(&slack, "Ev_MENTION").await;
    let asked = posts(&calls);
    assert_eq!(asked.len(), 1, "asked once, however often it polls");
    assert!(
        asked[0].starts_with(
            "Question: Which database should the test use?\n  1. Postgres\n  2. SQLite"
        )
    );

    // The reply answers the waiting agent instead of queueing a new request.
    ingress(
        &slack,
        &task_reply("U_ADA", "2", "1793296901.000001", "Ev_ANSWER"),
    )
    .await;
    for _ in 0..3 {
        step(&slack, "Ev_ANSWER").await;
    }
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT phase FROM zuse_rust_slack_jobs WHERE event_id='Ev_ANSWER'"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        "done"
    );
    let envelope: Value = sqlx::query_scalar("SELECT envelope FROM zuse_rust_mailbox_commands WHERE envelope->>'kind'='zuse.session.respond-input'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let envelope: zuse_protocol::cloud_commands::CommandEnvelope =
        serde_json::from_value(envelope).unwrap();
    assert!(
        envelope
            .actor
            .as_ref()
            .is_none_or(|actor| actor["kind"] != "slack")
    );
    let key = zuse_cloud_runtime::mailbox::CommandKey::parse(&encoded).unwrap();
    let command: Value = serde_json::from_slice(&key.decrypt(&envelope).unwrap()).unwrap();
    assert_eq!(command["payload"]["kind"], "respondInput");
    assert_eq!(command["payload"]["requestId"], "req-1");
    assert_eq!(
        command["payload"]["answers"],
        json!([{"questionId":"q1","labels":["SQLite"]}])
    );
    assert_eq!(posts(&calls).len(), 1, "an answer posts nothing of its own");
    drop(slack);
    finish(admin, pool, schema).await;
}

fn channel_reply(user: &str, text: &str, ts: &str, kind: &str, event_id: &str) -> Value {
    let mut event = json!({"type":kind,"user":user,"text":text,"ts":ts,"thread_ts":"1793296801.000001","channel":"C_ENGINEERING","event_ts":ts});
    if kind == "message" {
        event["channel_type"] = json!("channel");
    }
    json!({"team_id":"T_WORKSPACE","api_app_id":"A_ZUSE","event":event,"type":"event_callback","event_id":event_id,"event_time":1793296900})
}
#[test]
fn linked_thread_replies_route_only_for_the_linked_member() {
    let reply = links::linked_reply(
        &channel_reply(
            "U_ADA",
            "<@U_ZUSE> Ship it",
            "1793296900.1",
            "message",
            "Ev1",
        ),
        "U_ZUSE",
    )
    .unwrap();
    assert_eq!(reply.text, "Ship it");
    assert_eq!(reply.thread, "1793296801.000001");
    assert_eq!(links::route(&reply, None), links::Route::Default);
    assert_eq!(links::route(&reply, Some(false)), links::Route::Ignore);
    assert_eq!(links::route(&reply, Some(true)), links::Route::Inbox);
    let mention = links::linked_reply(
        &channel_reply(
            "U_ADA",
            "<@U_ZUSE> Ship it",
            "1793296900.1",
            "app_mention",
            "Ev2",
        ),
        "U_ZUSE",
    )
    .unwrap();
    assert_eq!(
        (mention.ts.as_str(), mention.text.as_str()),
        ("1793296900.1", "Ship it")
    );
    // A file-only reply in a linked thread is consumed but never queued.
    let empty = links::linked_reply(
        &channel_reply("U_ADA", "<@U_ZUSE>", "1793296900.2", "message", "Ev3"),
        "U_ZUSE",
    )
    .unwrap();
    assert_eq!(links::route(&empty, Some(true)), links::Route::Ignore);
    // People talking to each other in a linked thread: not for the chat.
    let people = links::linked_reply(
        &channel_reply("U_ADA", "<@U_SAM> lunch?", "1793296900.3", "message", "Ev5"),
        "U_ZUSE",
    )
    .unwrap();
    assert!(people.between_people);
    assert_eq!(links::route(&people, Some(true)), links::Route::Ignore);
    // Top-level messages, bot posts, edits, DMs and the bot itself are not thread replies.
    let mut top = channel_reply("U_ADA", "hi", "1793296801.000001", "message", "Ev4");
    assert!(links::linked_reply(&top, "U_ZUSE").is_none());
    top["event"].as_object_mut().unwrap().remove("thread_ts");
    assert!(links::linked_reply(&top, "U_ZUSE").is_none());
    let mut bot = channel_reply("U_ADA", "hi", "1793296900.3", "message", "Ev5");
    bot["event"]["bot_id"] = json!("B_ZUSE");
    assert!(links::linked_reply(&bot, "U_ZUSE").is_none());
    let mut edit = channel_reply("U_ADA", "hi", "1793296900.3", "message", "Ev6");
    edit["event"]["subtype"] = json!("message_changed");
    assert!(links::linked_reply(&edit, "U_ZUSE").is_none());
    let mut dm = channel_reply("U_ADA", "hi", "1793296900.3", "message", "Ev7");
    dm["event"]["channel_type"] = json!("im");
    assert!(links::linked_reply(&dm, "U_ZUSE").is_none());
    assert!(
        links::linked_reply(
            &channel_reply("U_ZUSE", "hi", "1793296900.3", "message", "Ev8"),
            "U_ZUSE"
        )
        .is_none()
    );
    let mut files = channel_reply("U_ADA", "see attached", "1793296900.4", "message", "Ev9");
    files["event"]["subtype"] = json!("file_share");
    files["event"]["files"] = json!([{"id":"F1"}]);
    assert!(
        links::linked_reply(&files, "U_ZUSE")
            .unwrap()
            .text
            .starts_with("see attached\n\n")
    );
}

#[test]
fn installation_scope_and_administration_are_enforced() {
    use crate::{
        access::Scope,
        auth::{Membership, MembershipRole},
    };
    let mut access = Access {
        actor: Principal {
            account_id: "alice".into(),
        },
        owner_id: "alice".into(),
        scope: Scope::Personal,
        membership: None,
    };
    assert!(http::installation_access(&access, None).unwrap());
    assert!(http::installation_access(&access, Some("alice")).unwrap());
    assert_eq!(
        http::installation_access(&access, Some("bob"))
            .unwrap_err()
            .code,
        "slack_team_bound_to_another_workspace"
    );
    access.scope = Scope::Organization {
        organization_id: "team".into(),
    };
    access.owner_id = "organization:team".into();
    access.membership = Some(Membership {
        id: "membership".into(),
        user_id: "alice".into(),
        organization_id: "team".into(),
        status: "active".into(),
        role: MembershipRole {
            slug: "member".into(),
        },
    });
    assert_eq!(
        http::installation_access(&access, None).unwrap_err().code,
        "workspace_admin_required"
    );
    assert!(!http::installation_access(&access, Some("organization:team")).unwrap());
    assert!(http::installation_access(&access, Some("organization:other")).is_err());
    for role in ["owner", "admin"] {
        access.membership.as_mut().unwrap().role.slug = role.into();
        assert!(http::installation_access(&access, None).unwrap());
    }
}

#[derive(Clone)]
struct WorkspaceIdentity {
    role: &'static str,
    active: bool,
}
#[async_trait::async_trait]
impl crate::auth::Identity for WorkspaceIdentity {
    async fn verify(&self, token: &str) -> Result<Principal, ApiError> {
        Identity.verify(token).await
    }
    async fn membership(
        &self,
        account: &str,
        org: &str,
    ) -> Result<crate::auth::Membership, ApiError> {
        Ok(crate::auth::Membership {
            id: "membership".into(),
            user_id: account.into(),
            organization_id: org.into(),
            status: if self.active { "active" } else { "inactive" }.into(),
            role: crate::auth::MembershipRole {
                slug: self.role.into(),
            },
        })
    }
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn linked_member_uses_the_selected_tenant_and_rechecks_membership() {
    let (admin, pool, schema, mut slack, _) = fixture().await;
    let member = Member {
        account_id: "organization:org-team".into(),
        actor_id: "user-bob".into(),
        organization_id: Some("org-team".into()),
        settings: serde_json::from_value(
            json!({"projectId":"create-project","agent":"claude-code","model":"claude-sonnet-5"}),
        )
        .unwrap(),
        revision: "r".into(),
    };
    for role in ["owner", "admin", "developer", "member", "billing"] {
        slack.app.identity = Arc::new(WorkspaceIdentity { role, active: true });
        let access = slack.member_access(&member).await;
        assert_eq!(access.is_ok(), role != "billing");
        if let Ok(access) = access {
            assert_eq!(access.owner_id, "organization:org-team");
            assert_eq!(access.actor.account_id, "user-bob");
            assert!(access.personal_membership().unwrap().is_some());
        }
    }
    slack.app.identity = Arc::new(WorkspaceIdentity {
        role: "admin",
        active: false,
    });
    assert!(slack.member_access(&member).await.is_err());
    slack.app.identity = Arc::new(WorkspaceIdentity {
        role: "admin",
        active: true,
    });
    let mut mismatched = member;
    mismatched.account_id = "organization:other".into();
    assert!(slack.member_access(&mismatched).await.is_err());
    drop(slack);
    finish(admin, pool, schema).await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn shared_event_url_preserves_legacy_automation_admission() {
    let (admin, pool, schema, mut slack, _) = fixture().await;
    sqlx::raw_sql(crate::runtime::automations::MIGRATION)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql("CREATE TABLE api_slack_installations(team_id text PRIMARY KEY,owner_id text,generation text,account_id text,sealed text); CREATE TABLE api_slack_members(team_id text,generation text,user_id text,account_id text,sealed text,PRIMARY KEY(team_id,generation,user_id));").execute(&pool).await.unwrap();
    let sealed = slack.master.seal_api("slack-installation\nT123\nU123\ngeneration", &json!({"botToken":"bot-fixture","userToken":"user-fixture","botUserId":"UBOT","zuse":{"accountId":"user-bob"}}).to_string()).unwrap();
    sqlx::query(
        "INSERT INTO api_slack_installations VALUES('T123','U123','generation','user-bob',$1)",
    )
    .bind(sealed)
    .execute(&pool)
    .await
    .unwrap();
    Arc::get_mut(slack.app.runtime.as_mut().unwrap())
        .unwrap()
        .automations = Some(Arc::new(crate::runtime::automations::Settings {
        public_origin: "https://fixture.test".into(),
        slack_signing_secret: Some("signing-fixture".to_owned().into()),
        github_webhook_secret: None,
        email_api_key: None,
        email_from: None,
        slack_connect_url: None,
        http: reqwest::Client::new(),
        slack_origin: "http://127.0.0.1:1/".parse().unwrap(),
        email_url: "http://127.0.0.1:1/".parse().unwrap(),
    }));
    let mut event: Value = serde_json::from_str(MENTION).unwrap();
    event["team_id"] = json!("T123");
    for _ in 0..2 {
        ingress(&slack, &event.to_string()).await;
    }
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM zuse_rust_automation_ingress WHERE account_id='user-bob'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 1);
    drop(slack);
    finish(admin, pool, schema).await;
}

/// INVARIANT (2026-12-21): automations are a side consumer of the shared
/// event URL. When their intake fails (here an old installation record that
/// no longer opens), Slack still gets 200 and the mention still becomes a
/// job. Before, the failure refused every event and a team's mentions were
/// dropped silently once Slack stopped retrying.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_failing_automation_intake_never_drops_a_mention() {
    let (admin, pool, schema, mut slack, _) = fixture().await;
    sqlx::raw_sql(crate::runtime::automations::MIGRATION)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql("CREATE TABLE api_slack_installations(team_id text PRIMARY KEY,owner_id text,generation text,account_id text,sealed text); CREATE TABLE api_slack_members(team_id text,generation text,user_id text,account_id text,sealed text,PRIMARY KEY(team_id,generation,user_id));").execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO api_slack_installations VALUES('T_WORKSPACE','U123','generation','user-bob','not-a-sealed-record')")
        .execute(&pool)
        .await
        .unwrap();
    Arc::get_mut(slack.app.runtime.as_mut().unwrap())
        .unwrap()
        .automations = Some(Arc::new(crate::runtime::automations::Settings {
        public_origin: "https://fixture.test".into(),
        slack_signing_secret: Some("signing-fixture".to_owned().into()),
        github_webhook_secret: None,
        email_api_key: None,
        email_from: None,
        slack_connect_url: None,
        http: reqwest::Client::new(),
        slack_origin: "http://127.0.0.1:1/".parse().unwrap(),
        email_url: "http://127.0.0.1:1/".parse().unwrap(),
    }));
    link(&slack).await;
    grant_all_scopes(&slack).await;
    // `ingress` asserts Slack gets 200.
    ingress(&slack, MENTION).await;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM zuse_rust_slack_jobs")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
    drop(slack);
    finish(admin, pool, schema).await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn cloud_channel_routes_mentions_and_owned_replies_without_a_desktop_inbox() {
    let (admin, pool, schema, slack, calls) = fixture().await;
    link(&slack).await;
    publish_intern(&slack).await;
    let body = json!({"workspaceId":"ws-bob","zapperId":"team-bot","teamId":"T_WORKSPACE","channelId":"C_TASKS"});
    // The same API request is safe to retry.
    for _ in 0..2 {
        assert_eq!(
            request(
                &slack.clone().router(),
                "/v1/cloud/slack/zappers",
                Some(body.clone())
            )
            .await
            .0,
            StatusCode::OK
        );
    }
    sqlx::query("UPDATE zuse_rust_slack_installs SET scope_owner='organization:other'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        request(
            &slack.clone().router(),
            "/v1/cloud/slack/zappers",
            Some(body.clone())
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    sqlx::query("UPDATE zuse_rust_slack_installs SET scope_owner='user-bob'")
        .execute(&pool)
        .await
        .unwrap();
    let mut mention: Value = serde_json::from_str(MENTION).unwrap();
    mention["event"]["channel"] = json!("C_TASKS");
    ingress(&slack, &mention.to_string()).await;
    ingress(&slack, &mention.to_string()).await;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM zuse_rust_slack_jobs")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
    slack.work_once().await.unwrap();
    let payload: String = sqlx::query_scalar("SELECT payload FROM zuse_rust_slack_jobs")
        .fetch_one(&pool)
        .await
        .unwrap();
    let e: Event = slack
        .open(
            &job_context("T_WORKSPACE", mention["event_id"].as_str().unwrap()),
            &payload,
        )
        .unwrap();
    assert_eq!(e.workspace.as_deref(), Some("ws-bob"));
    assert_eq!(e.session.as_deref(), Some("coordinator"));
    let request = zuse_protocol::slack::InternRequest::parse(&e.text).unwrap();
    assert_eq!(request.thread, e.thread);
    assert_eq!(request.channel, "C_TASKS");
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT phase FROM zuse_rust_slack_jobs")
            .fetch_one(&pool)
            .await
            .unwrap(),
        "enqueue"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM zuse_rust_slack_inbox")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    // A worker report is associated with its creating coordinator turn, then
    // persisted once even if report delivery restarts before deleting its row.
    sqlx::raw_sql(include_str!("../../migrations/0094_zapper_threads.sql"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql("CREATE TABLE zuse_rust_task_command_execution(workspace_id text,session_id text,message_id text,created_at bigint)").execute(&pool).await.unwrap();
    let origin = format!(
        "cloud-slack-{}-message",
        hash(&format!("{}:{}", e.team, e.id))
    );
    sqlx::query(
        "INSERT INTO zuse_rust_task_command_execution VALUES('ws-bob','coordinator',$1,$2)",
    )
    .bind(&origin)
    .bind(now())
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO zuse_rust_zapper_threads VALUES('ws-alice','ws-bob','coordinator','team-bot','worker','Worker', $1)").bind(now()+1).execute(&pool).await.unwrap();
    for _ in 0..2 {
        crate::runtime::intern_threads::queue_worker_replies(
            &pool,
            &slack.master,
            "ws-alice",
            "turn:completed",
            "cloud-slack-report-message",
            now(),
        )
        .await
        .unwrap();
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM zuse_rust_slack_jobs WHERE event_id LIKE 'zapper-update-%'"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
    );
    let payload: String = sqlx::query_scalar(
        "SELECT payload FROM zuse_rust_slack_jobs WHERE event_id LIKE 'zapper-update-%'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let report_id = format!("zapper-update-{}", hash("ws-alice:turn:completed"));
    let report: Event = slack
        .open(&job_context("T_WORKSPACE", &report_id), &payload)
        .unwrap();
    assert_eq!(report.thread, e.thread);
    assert_eq!(
        report.result_message.as_deref(),
        Some("cloud-slack-report-message")
    );
    // A worker created by a non-Slack turn cannot post into a nearby Slack thread.
    sqlx::query("UPDATE zuse_rust_task_command_execution SET message_id='desktop-message'")
        .execute(&pool)
        .await
        .unwrap();
    crate::runtime::intern_threads::queue_worker_replies(
        &pool,
        &slack.master,
        "ws-alice",
        "other:completed",
        "other-message",
        now(),
    )
    .await
    .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM zuse_rust_slack_jobs WHERE event_id LIKE 'zapper-update-%'"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
    );
    let mut reply = mention.clone();
    reply["event_id"] = json!("reply-event");
    reply["event"]["type"] = json!("message");
    reply["event"]["channel_type"] = json!("channel");
    reply["event"]["thread_ts"] = mention["event"]["ts"].clone();
    reply["event"]["ts"] = json!("1793296802.000001");
    reply["event"]["text"] = json!("Continue");
    assert!(
        slack
            .intern_event(&reply, "U_ZUSE")
            .await
            .unwrap()
            .is_some()
    );
    reply["event"]["thread_ts"] = json!("unrelated-thread");
    assert!(
        slack
            .intern_event(&reply, "U_ZUSE")
            .await
            .unwrap()
            .is_none()
    );
    reply["event"]["type"] = json!("app_mention");
    reply["event"]["user"] = json!("U_UNLINKED");
    ingress(&slack, &reply.to_string()).await;
    // Keep the admitted member's pending job out of this authorization check.
    sqlx::query("UPDATE zuse_rust_slack_jobs SET next_at=$1 WHERE event_id<> 'reply-event'")
        .bind(now() + 60000)
        .execute(&pool)
        .await
        .unwrap();
    slack.work_once().await.unwrap();
    // A personal Intern stays its owner's: an unlinked person is told why,
    // never asked to connect Slack.
    let posts: Vec<String> = calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(m, _)| m == "chat.postMessage")
        .map(|(_, b)| b["text"].as_str().unwrap_or("").to_owned())
        .collect();
    assert!(
        posts.iter().any(|text| text == interns::PERSONAL),
        "{posts:?}"
    );
    assert!(!posts.iter().any(|text| text.contains("Connect your Slack")));
    finish(admin, pool, schema).await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn shared_channel_menu_names_numbers_and_thread_affinity() {
    let (admin, pool, schema, slack, calls) = fixture().await;
    link(&slack).await;
    publish_intern(&slack).await;
    publish_named_intern(&slack, "user-bob", "pixel", "Pixel", "pixel-session").await;
    for id in ["team-bot", "pixel", "team-bot"] {
        let body = json!({"workspaceId":"ws-bob","zapperId":id,"teamId":"T_WORKSPACE","channelId":"C_TASKS"});
        assert_eq!(
            request(
                &slack.clone().router(),
                "/v1/cloud/slack/zappers",
                Some(body)
            )
            .await
            .0,
            StatusCode::OK
        );
    }
    let mut mention: Value = serde_json::from_str(MENTION).unwrap();
    mention["event"]["channel"] = json!("C_TASKS");
    ingress(&slack, &mention.to_string()).await;
    slack.work_once().await.unwrap();
    assert!(calls.lock().unwrap().iter().any(|(method, body)| {
        let text = body["text"].as_str().unwrap_or_default();
        method == "chat.postMessage"
            && text.contains("Team Bot")
            && text.contains("Pixel")
            && text.contains("@Zuse 1")
    }));
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM zuse_rust_slack_threads")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    let root = mention["event"]["ts"].clone();
    for (n, text, thread, expected, task) in [
        (1, "<@U_ZUSE> pIXel: fix UI", true, Some("pixel"), "fix UI"),
        (2, "<@U_ZUSE> continue", true, Some("pixel"), "continue"),
        (3, "<@U_ZUSE> Team Bot change", true, None, ""),
        (4, "<@U_ZUSE> 1 fix CI", false, Some("team-bot"), "fix CI"),
        (
            5,
            "<@U_ZUSE> Team Bot, fix CI",
            false,
            Some("team-bot"),
            "fix CI",
        ),
    ] {
        let id = format!("multi-{n}");
        let mut event = mention.clone();
        event["event_id"] = json!(id);
        event["event"]["text"] = json!(text);
        event["event"]["ts"] = json!(format!("179329680{n}.000100"));
        if thread {
            event["event"]["thread_ts"] = root.clone();
        }
        ingress(&slack, &event.to_string()).await;
        slack.work_once().await.unwrap();
        let (phase, payload): (String, String) =
            sqlx::query_as("SELECT phase,payload FROM zuse_rust_slack_jobs WHERE event_id=$1")
                .bind(&id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let saved: Event = slack
            .open(&job_context("T_WORKSPACE", &id), &payload)
            .unwrap();
        assert_eq!(saved.intern.as_deref(), expected);
        if expected.is_some() {
            assert_eq!(phase, "enqueue");
            assert_eq!(
                zuse_protocol::slack::InternRequest::parse(&saved.text)
                    .unwrap()
                    .text,
                task
            );
        } else {
            assert_eq!(phase, "done");
        }
        // Isolate routing from actual coordinator execution.
        sqlx::query("UPDATE zuse_rust_slack_jobs SET phase='done' WHERE event_id=$1")
            .bind(&id)
            .execute(&pool)
            .await
            .unwrap();
    }
    finish(admin, pool, schema).await;
}

async fn publish_intern(slack: &Slack) {
    publish_intern_as(slack, "user-bob").await
}
async fn publish_intern_as(slack: &Slack, owner: &str) {
    publish_named_intern(slack, owner, "team-bot", "Team Bot", "coordinator").await;
}
async fn publish_named_intern(slack: &Slack, owner: &str, id: &str, name: &str, coordinator: &str) {
    let snapshot = json!({"zapper":{"id":id,"revision":1,"config":{
        "name":name,"purpose":"Help the team","homeDeviceId":"cloud","repositories":[],
        "coordinatorModel":{"harness":"claude-code","model":null},"workerDeviceId":"cloud",
        "maxConcurrentWorkers":4,"maxFollowups":2,"avatar":{"mascot":"smile","color":"pink"}},
        "status":"active","coordinatorChatId":coordinator,"previousCoordinatorChats":[],"workers":[],"decisions":[]},
        "files":[],"events":[]});
    let sealed = slack
        .master
        .seal_api(
            &format!("zapper-snapshot\n{owner}\nws-bob\n{id}"),
            &snapshot.to_string(),
        )
        .unwrap();
    sqlx::query("INSERT INTO zuse_rust_zapper_snapshots VALUES('ws-bob',$2,$1,1)")
        .bind(sealed)
        .bind(id)
        .execute(&slack.pool)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_intern_reads_its_channel_and_unasked_posts_stop_until_someone_answers() {
    let (admin, pool, schema, slack, calls) = fixture().await;
    link(&slack).await;
    publish_intern(&slack).await;
    // The computer's own credential, as its runtime presents it.
    sqlx::query("UPDATE api_cloud_workspaces SET runtime_credential_hash=$1,request_config=request_config||$2 WHERE workspace_id='ws-bob'")
        .bind(hash("bob"))
        .bind(json!({"runtimeGeneration":1,"gatewayEpoch":1,"runtimeBootstrapReceipt":{"workspaceId":"ws-bob","generation":1,"gatewayEpoch":1},"runtimeCredentialExpiresAtMs":now()+600_000,"runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC}))
        .execute(&pool)
        .await
        .unwrap();
    let app = slack.clone().router();
    let ask = |request: Value, id: &str, unprompted: bool| {
        let app = app.clone();
        let body =
            json!({"zapperId":"team-bot","request":request,"messageId":id,"unprompted":unprompted});
        async move { request_json(&app, "/v1/cloud/workspaces/ws-bob/runtime/slack", body).await }
    };
    let post = |text: &str| json!({"action":"post","text":text});
    // Not linked to a channel: nothing to read, and no error to work around.
    assert_eq!(
        ask(json!({"action":"read"}), "", false).await["linked"],
        false
    );
    let bind = json!({"workspaceId":"ws-bob","zapperId":"team-bot","teamId":"T_WORKSPACE","channelId":"C_TASKS"});
    assert_eq!(
        request(&app, "/v1/cloud/slack/zappers", Some(bind)).await.0,
        StatusCode::OK
    );

    let all = ask(json!({"action":"read"}), "", false).await;
    let texts: Vec<_> = all["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["text"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        texts,
        [
            "old news",
            "Posted earlier",
            "@Ada Lovelace deploys are failing"
        ]
    );

    // A post nobody asked for, retried: Slack sees it once.
    assert_eq!(
        ask(post("<!channel> hi"), "turn-1", true).await["posted"],
        true
    );
    assert_eq!(ask(post("again"), "turn-1", true).await["posted"], false);
    let posts = || {
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(method, _)| method == "chat.postMessage")
            .map(|(_, body)| body.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(posts().len(), 1);
    assert_eq!(posts()[0]["username"], "Team Bot");
    assert_eq!(posts()[0]["channel"], "C_TASKS");
    assert_eq!(posts()[0]["text"], "&lt;!channel&gt; hi");
    // Its own post is not news to it; messages after `since` are.
    let new = ask(
        json!({"action":"read","since":1_793_296_760_000i64}),
        "",
        false,
    )
    .await;
    assert_eq!(new["messages"].as_array().unwrap().len(), 1);
    assert_eq!(new["messages"][0]["author"], "Ada Lovelace");

    // Replies in the conversation it started reach it without a mention.
    let mut reply: Value = serde_json::from_str(MENTION).unwrap();
    reply["event_id"] = json!("Ev_ANSWER");
    reply["event"]["channel"] = json!("C_TASKS");
    reply["event"]["channel_type"] = json!("channel");
    reply["event"]["type"] = json!("message");
    reply["event"]["thread_ts"] = json!("1793296801.000001");
    reply["event"]["ts"] = json!("1793296905.000001");
    reply["event"]["text"] = json!("Sounds good, go ahead");
    assert!(
        slack
            .intern_event(&reply, "U_ZUSE")
            .await
            .unwrap()
            .is_some()
    );
    // A reply that mentions Zuse also arrives as `app_mention`; its message
    // copy must not become a second request.
    let mut copy = reply.clone();
    copy["event"]["text"] = json!("<@U_ZUSE> Sounds good, go ahead");
    assert!(slack.intern_event(&copy, "U_ZUSE").await.unwrap().is_none());

    for turn in ["turn-2", "turn-3"] {
        assert_eq!(ask(post("hm"), turn, true).await["posted"], true);
    }
    let held = ask(post("hello?"), "turn-4", true).await;
    assert_eq!(held["posted"], false);
    assert!(
        held["reason"]
            .as_str()
            .unwrap()
            .contains("Nobody has answered")
    );
    // What a person asks for still goes out.
    assert_eq!(ask(post("as asked"), "asked", false).await["posted"], true);
    // A bot answering doesn't count; a person does.
    let mut bot = reply.clone();
    bot["event_id"] = json!("Ev_BOT");
    bot["event"]["bot_id"] = json!("B_OTHER");
    ingress(&slack, &bot.to_string()).await;
    assert_eq!(ask(post("hello?"), "turn-4", true).await["posted"], false);
    ingress(&slack, &reply.to_string()).await;
    assert_eq!(ask(post("thanks"), "turn-4", true).await["posted"], true);

    // Joining someone's thread doesn't claim it.
    let join = json!({"action":"post","text":"fixed","thread":"1793296900.000001"});
    assert_eq!(ask(join, "asked-2", false).await["posted"], true);
    assert_eq!(posts().last().unwrap()["thread_ts"], "1793296900.000001");
    let claimed: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM zuse_rust_slack_threads WHERE thread_ts='1793296900.000001'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(claimed, 0);

    // Another computer's credential can't use this one's channel.
    let wrong = json!({"zapperId":"team-bot","request":{"action":"read"}});
    let (status, _) = request(
        &app,
        "/v1/cloud/workspaces/ws-alice/runtime/slack",
        Some(wrong),
    )
    .await;
    assert!(status.is_client_error());
    finish(admin, pool, schema).await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_private_channel_is_read_only_for_its_members() {
    let (admin, pool, schema, slack, _) = fixture().await;
    link(&slack).await;
    let private = Router::new().route(
        "/{method}",
        axum::routing::get(
            |axum::extract::Path(method): axum::extract::Path<String>| async move {
                if method == "conversations.info" {
                    return axum::Json(
                        json!({"ok":true,"channel":{"name":"secret","is_member":true,"is_private":true}}),
                    );
                }
                mock_get(axum::extract::Path(method), Default::default()).await
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut slack = slack;
    slack.api_origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, private).await.unwrap() });
    sqlx::query("INSERT INTO zuse_rust_slack_links(link_id,account_id,actor_id,chat_key,team_id,channel_id,channel_name,thread_ts,created_at) VALUES('l','user-bob','user-bob','chat:c','T_WORKSPACE','C_SECRET','secret','1.1',1)")
        .execute(&pool)
        .await
        .unwrap();
    let app = slack.clone().router();
    let body = json!({"chatKey":"chat:c","request":{"action":"read"}});
    let read = || request(&app, "/v1/cloud/slack/channel", Some(body.clone()));
    assert_eq!(read().await.0, StatusCode::FORBIDDEN);
    // The fixture's channel has one member; make that the linked person.
    sqlx::query("UPDATE zuse_rust_slack_members SET user_id='U_SOMEONE'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(read().await.0, StatusCode::OK);
    finish(admin, pool, schema).await;
}

async fn request_json(app: &Router, path: &str, body: Value) -> Value {
    let (status, value) = request(app, path, Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{value}");
    value
}

/// Every member of the team; `user-eve` has left it.
#[derive(Clone)]
struct TeamIdentity;
#[async_trait::async_trait]
impl crate::auth::Identity for TeamIdentity {
    async fn verify(&self, token: &str) -> Result<Principal, ApiError> {
        Identity.verify(token).await
    }
    async fn membership(
        &self,
        account: &str,
        org: &str,
    ) -> Result<crate::auth::Membership, ApiError> {
        Ok(crate::auth::Membership {
            id: format!("m-{account}"),
            user_id: account.into(),
            organization_id: org.into(),
            status: if account == "user-eve" {
                "inactive"
            } else {
                "active"
            }
            .into(),
            role: crate::auth::MembershipRole {
                slug: "member".into(),
            },
        })
    }
}

/// A teammate who did not create a team's Intern may message it from Slack:
/// the request is admitted as theirs (its author) and nobody mapped to the
/// team is told to connect Slack. Someone no longer in the team is refused
/// with a clear message.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_teammate_messages_a_team_intern_from_slack_and_an_outsider_is_refused() {
    let (admin, pool, schema, mut slack, calls) = fixture().await;
    slack.app.identity = Arc::new(TeamIdentity);
    team_authority(&slack, &pool, true).await;
    link(&slack).await;
    // Alice created the Intern in the team; Bob (U_ADA) and Eve are mapped.
    sqlx::raw_sql(
        "UPDATE zuse_rust_slack_installs SET scope_owner='organization:org-team';
         DELETE FROM zuse_rust_slack_members;
         UPDATE api_cloud_workspaces SET account_id='organization:org-team',request_config=request_config||'{\"computerPurpose\":\"zapper\",\"rustActorId\":\"user-alice\",\"sharingPolicy\":{\"audience\":\"private\",\"permission\":\"view\",\"creatorSubject\":\"user-alice\",\"creatorMembershipId\":\"m-user-alice\",\"grants\":[],\"revision\":1}}'::jsonb WHERE workspace_id='ws-bob'",
    )
    .execute(&pool)
    .await
    .unwrap();
    for (user, actor) in [("U_ADA", "user-bob"), ("U_EVE", "user-eve")] {
        sqlx::query("INSERT INTO zuse_rust_slack_members VALUES('T_WORKSPACE',$1,'organization:org-team',$2,'org-team',$3,'revision')")
            .bind(user)
            .bind(actor)
            .bind(json!({"projectId":"create-project","agent":"claude-code","model":"claude-sonnet-5"}))
            .execute(&pool)
            .await
            .unwrap();
    }
    publish_intern_as(&slack, "organization:org-team").await;
    sqlx::query("INSERT INTO zuse_rust_slack_zappers(team_id,channel_id,channel_name,account_id,workspace_id,zapper_id) VALUES('T_WORKSPACE','C_TASKS','tasks','organization:org-team','ws-bob','team-bot')")
        .execute(&pool)
        .await
        .unwrap();
    let posted = |needle: &str| {
        calls.lock().unwrap().iter().any(|(m, b)| {
            m == "chat.postMessage" && b["text"].as_str().unwrap_or("").contains(needle)
        })
    };

    let mut mention: Value = serde_json::from_str(MENTION).unwrap();
    mention["event"]["channel"] = json!("C_TASKS");
    ingress(&slack, &mention.to_string()).await;
    slack.work_once().await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT phase FROM zuse_rust_slack_jobs")
            .fetch_one(&pool)
            .await
            .unwrap(),
        "enqueue"
    );
    let (account, author, intern): (String, String, String) = sqlx::query_as(
        "SELECT account_id,actor_id,zapper_id FROM zuse_rust_slack_threads WHERE channel_id='C_TASKS'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (account.as_str(), author.as_str(), intern.as_str()),
        ("organization:org-team", "user-bob", "team-bot")
    );
    assert!(!posted("Connect your Slack account"));
    // Bob may message the Intern but not link or unlink its channel.
    let as_bob = |method: &str, path: &str, body: Option<Value>| {
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header("authorization", "Bearer bob")
            .header("x-zuse-workspace", "organization:org-team");
        if body.is_some() {
            builder = builder.header("content-type", "application/json");
        }
        builder
            .body(Body::from(body.map(|b| b.to_string()).unwrap_or_default()))
            .unwrap()
    };
    let router = slack.clone().router();
    let response = router
        .clone()
        .oneshot(as_bob(
            "POST",
            "/v1/cloud/slack/zappers",
            Some(json!({"workspaceId":"ws-bob","zapperId":"team-bot","remove":true})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = router
        .oneshot(as_bob(
            "GET",
            "/v1/cloud/slack/zappers?workspaceId=ws-bob&zapperId=team-bot",
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let view: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(view["canManage"], false);
    assert_eq!(view["link"]["channelId"], "C_TASKS");
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM zuse_rust_slack_zappers")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );

    // Eve left the team: refused, and not told to connect Slack.
    sqlx::query("UPDATE zuse_rust_slack_jobs SET next_at=$1")
        .bind(now() + 60_000)
        .execute(&pool)
        .await
        .unwrap();
    let mut outsider = mention.clone();
    outsider["event_id"] = json!("Ev_OUTSIDER");
    outsider["event"]["user"] = json!("U_EVE");
    outsider["event"]["ts"] = json!("1793296900.000100");
    outsider["event"]["event_ts"] = json!("1793296900.000100");
    ingress(&slack, &outsider.to_string()).await;
    slack.work_once().await.unwrap();
    assert!(posted(
        "Only members of the Zuse workspace that owns this Intern can message it."
    ));
    assert!(!posted("Connect your Slack account"));
    drop(slack);
    finish(admin, pool, schema).await;
}

/// A team Intern linked to a channel where Alice owns it, and nobody else
/// in the Slack workspace has linked a Zuse account.
async fn unlinked_team_intern(slack: &Slack, pool: &PgPool) {
    team_authority(slack, pool, true).await;
    link(slack).await;
    sqlx::raw_sql(
        "UPDATE zuse_rust_slack_installs SET scope_owner='organization:org-team';
         DELETE FROM zuse_rust_slack_members;
         UPDATE api_cloud_workspaces SET account_id='organization:org-team',request_config=request_config||'{\"computerPurpose\":\"zapper\",\"rustActorId\":\"user-alice\",\"sharingPolicy\":{\"audience\":\"private\",\"permission\":\"view\",\"creatorSubject\":\"user-alice\",\"creatorMembershipId\":\"m-user-alice\",\"grants\":[],\"revision\":1}}'::jsonb WHERE workspace_id='ws-bob'",
    )
    .execute(pool)
    .await
    .unwrap();
    publish_intern_as(slack, "organization:org-team").await;
    sqlx::query("INSERT INTO zuse_rust_slack_zappers(team_id,channel_id,channel_name,account_id,workspace_id,zapper_id) VALUES('T_WORKSPACE','C_TASKS','tasks','organization:org-team','ws-bob','team-bot')")
        .execute(pool)
        .await
        .unwrap();
}
fn mention_from(user: &str, id: &str, ts: &str) -> Value {
    let mut mention: Value = serde_json::from_str(MENTION).unwrap();
    mention["event_id"] = json!(id);
    mention["event"]["channel"] = json!("C_TASKS");
    mention["event"]["user"] = json!(user);
    mention["event"]["ts"] = json!(ts);
    mention["event"]["event_ts"] = json!(ts);
    mention["event"]["text"] = json!("<@U_ZUSE> wiz 2.0 pick this up");
    mention
}
async fn job_event(slack: &Slack, id: &str) -> (String, Event) {
    let (phase, payload): (String, String) =
        sqlx::query_as("SELECT phase,payload FROM zuse_rust_slack_jobs WHERE event_id=$1")
            .bind(id)
            .fetch_one(&slack.pool)
            .await
            .unwrap();
    (
        phase,
        slack
            .open(&job_context("T_WORKSPACE", id), &payload)
            .unwrap(),
    )
}
fn slack_posts(calls: &std::sync::Mutex<Vec<(String, Value)>>) -> Vec<String> {
    calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(m, _)| m == "chat.postMessage" || m == "chat.update")
        .map(|(_, b)| b["text"].as_str().unwrap_or("").to_owned())
        .collect()
}

/// Anyone in the installed Slack workspace may message a team Intern without
/// linking a Zuse account. The request runs as the Intern's owner, through
/// the same admission as the owner's own message, and keeps who asked: the
/// Slack user on the request and their name in what the Intern reads. A
/// plain reply in the Intern's thread from them works the same way.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn anyone_in_the_slack_workspace_messages_a_team_intern_as_its_owner() {
    let (admin, pool, schema, mut slack, calls) = fixture().await;
    slack.app.identity = Arc::new(TeamIdentity);
    unlinked_team_intern(&slack, &pool).await;

    let mention = mention_from("U_DIOGO", "Ev_DIOGO", "1793296800.000100");
    ingress(&slack, &mention.to_string()).await;
    slack.work_once().await.unwrap();
    let (phase, event) = job_event(&slack, "Ev_DIOGO").await;
    assert_eq!(phase, "enqueue", "{:?}", slack_posts(&calls));
    assert_eq!(event.user, "U_DIOGO");
    assert!(event.workspace_member);
    assert_eq!(event.workspace.as_deref(), Some("ws-bob"));
    assert_eq!(event.intern.as_deref(), Some("team-bot"));
    let request = zuse_protocol::slack::InternRequest::parse(&event.text).unwrap();
    assert_eq!(
        (
            request.author,
            request.channel,
            request.thread,
            request.text
        ),
        (
            "Diogo",
            "C_TASKS",
            "1793296800.000100",
            "wiz 2.0 pick this up"
        )
    );
    // Admitted and recorded as the Intern's owner.
    let (account, actor): (String, String) = sqlx::query_as(
        "SELECT account_id,actor_id FROM zuse_rust_slack_threads WHERE channel_id='C_TASKS' AND thread_ts='1793296800.000100'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (account.as_str(), actor.as_str()),
        ("organization:org-team", "user-alice")
    );
    assert!(
        !slack_posts(&calls)
            .iter()
            .any(|text| text.contains("Connect your Slack") || text == interns::OUTSIDER),
        "{:?}",
        slack_posts(&calls)
    );

    // The first request is being followed; a reply in its thread needs no
    // mention and runs the same way.
    sqlx::query("UPDATE zuse_rust_slack_jobs SET phase='poll',next_at=$1")
        .bind(now() + 3_600_000)
        .execute(&pool)
        .await
        .unwrap();
    let mut reply = mention.clone();
    reply["event_id"] = json!("Ev_DIOGO_REPLY");
    reply["event"]["type"] = json!("message");
    reply["event"]["channel_type"] = json!("channel");
    reply["event"]["thread_ts"] = json!("1793296800.000100");
    reply["event"]["ts"] = json!("1793296805.000100");
    reply["event"]["event_ts"] = json!("1793296805.000100");
    reply["event"]["text"] = json!("also check the flaky test");
    ingress(&slack, &reply.to_string()).await;
    step(&slack, "Ev_DIOGO_REPLY").await;
    let (phase, event) = job_event(&slack, "Ev_DIOGO_REPLY").await;
    assert_eq!(phase, "enqueue", "{:?}", slack_posts(&calls));
    assert_eq!(event.user, "U_DIOGO");
    let request = zuse_protocol::slack::InternRequest::parse(&event.text).unwrap();
    assert_eq!(
        (request.author, request.thread, request.text),
        ("Diogo", "1793296800.000100", "also check the flaky test")
    );
    drop(slack);
    finish(admin, pool, schema).await;
}

/// Only people in the installed Slack workspace count: someone from another
/// team in a shared channel, or a guest, is told plainly why and nothing is
/// created. Bots are never answered, whether Slack marks the event or only
/// the user.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn outsiders_are_refused_and_bots_ignored_by_a_team_intern() {
    let (admin, pool, schema, mut slack, calls) = fixture().await;
    slack.app.identity = Arc::new(TeamIdentity);
    unlinked_team_intern(&slack, &pool).await;
    let threads = || async {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM zuse_rust_slack_threads")
            .fetch_one(&pool)
            .await
            .unwrap()
    };

    for (user, id, ts) in [
        ("U_EXTERNAL", "Ev_EXTERNAL", "1793296810.000100"),
        ("U_GUEST", "Ev_GUEST", "1793296811.000100"),
    ] {
        ingress(&slack, &mention_from(user, id, ts).to_string()).await;
        step(&slack, id).await;
        let (phase, _) = job_event(&slack, id).await;
        assert_eq!(phase, "done");
    }
    let posts = slack_posts(&calls);
    assert_eq!(
        posts
            .iter()
            .filter(|text| *text == interns::OUTSIDER)
            .count(),
        2,
        "{posts:?}"
    );
    assert!(!posts.iter().any(|text| text.contains("Connect your Slack")));
    assert_eq!(threads().await, 0);

    // A message Slack marks as a bot's never becomes a job.
    let mut bot_message = mention_from("U_ROBOT", "Ev_BOT_ID", "1793296812.000100");
    bot_message["event"]["bot_id"] = json!("B_OTHER");
    ingress(&slack, &bot_message.to_string()).await;
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM zuse_rust_slack_jobs WHERE event_id='Ev_BOT_ID'"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        0
    );
    // A bot user Slack doesn't mark on the event ends silently.
    let before = slack_posts(&calls).len();
    ingress(
        &slack,
        &mention_from("U_ROBOT", "Ev_ROBOT", "1793296813.000100").to_string(),
    )
    .await;
    step(&slack, "Ev_ROBOT").await;
    let (phase, _) = job_event(&slack, "Ev_ROBOT").await;
    assert_eq!(phase, "done");
    assert_eq!(slack_posts(&calls).len(), before);
    assert_eq!(threads().await, 0);
    drop(slack);
    finish(admin, pool, schema).await;
}

#[test]
fn only_full_members_of_the_installed_team_count_as_its_people() {
    use interns::SlackSender as S;
    let kind = |user: Value| interns::sender_kind(&user, "T_WORKSPACE");
    assert_eq!(kind(json!({"team_id":"T_WORKSPACE"})), S::Member);
    assert_eq!(kind(json!({"team_id":"T_PARTNER"})), S::Outsider);
    assert_eq!(kind(json!({})), S::Outsider);
    assert_eq!(
        kind(json!({"team_id":"T_WORKSPACE","is_restricted":true})),
        S::Outsider
    );
    assert_eq!(
        kind(json!({"team_id":"T_WORKSPACE","is_ultra_restricted":true})),
        S::Outsider
    );
    assert_eq!(
        kind(json!({"team_id":"T_WORKSPACE","deleted":true})),
        S::Outsider
    );
    assert_eq!(
        kind(json!({"team_id":"T_WORKSPACE","is_stranger":true})),
        S::Outsider
    );
    assert_eq!(
        kind(json!({"team_id":"T_WORKSPACE","is_bot":true})),
        S::Ignored
    );
    assert_eq!(
        kind(json!({"team_id":"T_PARTNER","is_app_user":true})),
        S::Ignored
    );
}

#[test]
fn saved_slack_settings_become_the_same_preference_as_a_picker_pick() {
    use zuse_protocol::{HarnessId, cloud_launch::Payer};
    // Older links saved Claude Code as `claude`; an empty model is the
    // agent's default.
    let claude = super::preference("claude", "");
    assert_eq!(claude.agent, Some(HarnessId::ClaudeCode));
    assert_eq!(claude.model, None);
    // A credit model is paid with credits, whoever's agent lists it.
    let credits = super::preference("zuse", "managed/sonnet");
    assert_eq!(credits.agent, None);
    assert_eq!(credits.payer, Some(Payer::Credits));
    assert_eq!(credits.model.as_deref(), Some("managed/sonnet"));
    let codex = super::preference("codex", "gpt-6");
    assert_eq!(codex.agent, Some(HarnessId::Codex));
    assert_eq!(codex.payer, None);
}

/// The runtime checks team members with the same identity Slack does, and
/// the team has a plan (or not).
async fn team_authority(slack: &Slack, pool: &PgPool, paid: bool) {
    slack
        .app
        .runtime
        .as_ref()
        .unwrap()
        .configure_scope_authority(Arc::new(TeamIdentity), None, true)
        .unwrap();
    sqlx::raw_sql("CREATE TABLE IF NOT EXISTS api_github_enrollments(organization_id text,account_id text,installation_id bigint,data jsonb); CREATE TABLE IF NOT EXISTS api_github_join_policies(organization_id text,installation_id bigint,data jsonb); ALTER TABLE api_entitlements ADD COLUMN IF NOT EXISTS period_start bigint; ALTER TABLE api_cloud_billing_periods ADD COLUMN IF NOT EXISTS plan_id text")
        .execute(pool)
        .await
        .unwrap();
    if paid {
        sqlx::query("INSERT INTO api_entitlements(entitlement_id,account_id,kind,offer_id,provider,provider_subscription_id,status,paid_through,created_at,updated_at,period_start) VALUES('team-plan','organization:org-team','cloud-workspace','cloud-starter-v1','polar','team-subscription','active',$1,0,0,$2)")
            .bind(now() + 86_400_000)
            .bind(now() - 1000)
            .execute(pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO api_cloud_billing_periods(period_id,account_id,status,period_start,period_end,included_provider_cost_micros,markup_basis_points,overage_cap_micros,provider_subscription_id,plan_id) VALUES('team-period','organization:org-team','active',$1,$2,100000,500,50000,'team-subscription','cloud')")
            .bind(now() - 1000)
            .bind(now() + 86_400_000)
            .execute(pool)
            .await
            .unwrap();
    }
}

/// A team's Slack request is checked exactly as delivery will check it
/// before anything is created: when it would be refused, the thread gets a
/// plain reason and ⚠️, and no computer, chat or thread is made.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_refused_team_slack_request_creates_nothing_and_says_what_to_do() {
    let (admin, pool, schema, mut slack, calls) = fixture().await;
    slack.app.identity = Arc::new(TeamIdentity);
    // The team has no plan, so its computers could never take the request.
    team_authority(&slack, &pool, false).await;
    link(&slack).await;
    sqlx::raw_sql(
        "UPDATE zuse_rust_slack_installs SET scope_owner='organization:org-team';
         UPDATE zuse_rust_slack_members SET account_id='organization:org-team',organization_id='org-team'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let workspaces = || async {
        sqlx::query_scalar::<_, i64>("SELECT (SELECT count(*) FROM api_cloud_workspaces WHERE idempotency_key LIKE 'slack-thread:%')+(SELECT count(*) FROM zuse_rust_slack_threads)+(SELECT count(*) FROM zuse_rust_mailbox_commands)")
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    ingress(&slack, MENTION).await;
    for _ in 0..3 {
        due(&slack).await;
        slack.clone().work_once().await.unwrap();
    }
    assert_eq!(
        workspaces().await,
        0,
        "nothing is created for a refused request"
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT phase FROM zuse_rust_slack_jobs")
            .fetch_one(&pool)
            .await
            .unwrap(),
        "done"
    );
    {
        let calls = calls.lock().unwrap();
        let posts: Vec<&str> = calls
            .iter()
            .filter(|(method, _)| method == "chat.postMessage")
            .map(|(_, body)| body["text"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(
            posts,
            [
                "This Zuse workspace needs a plan to run tasks. Ask a workspace admin to choose one in Zuse settings, then send this again."
            ]
        );
        assert!(
            calls
                .iter()
                .any(|(method, body)| method == "reactions.add" && body["name"] == "warning")
        );
    }
    drop(slack);
    finish(admin, pool, schema).await;
}

#[test]
fn slack_failures_read_as_what_to_do_never_as_codes() {
    use super::worker::{delivery_failure, refusal_text};
    let revoked = "Your Zuse access to this workspace changed, so this request didn't run. Ask a workspace admin to restore it, then send it again.";
    assert_eq!(refusal_text("organization-access-revoked"), revoked);
    assert_eq!(refusal_text("organization_access_denied"), revoked);
    assert_eq!(
        delivery_failure("rejected", Some("organization-access-revoked")),
        Some(revoked)
    );
    for (state, category) in [
        ("rejected", Some("runtime-storage-replaced")),
        ("expired", None),
        ("rejected", None),
    ] {
        assert_eq!(
            delivery_failure(state, category),
            Some("Zuse couldn't start this task. Try again in a moment.")
        );
    }
    assert_eq!(delivery_failure("accepted", None), None);
    assert_eq!(delivery_failure("applied", None), None);
    for code in [
        "cloud_workspace_runtime_not_ready",
        "something_new",
        "slack_runtime_update_required",
    ] {
        let text = refusal_text(code);
        assert!(!text.contains('(') && !text.contains('_'), "{text}");
    }
    for state in ["rejected", "expired", "cancelled", "outcome-unknown"] {
        let text = delivery_failure(state, Some("internal-category")).unwrap();
        assert!(
            !text.contains(&format!("({state})"))
                && !text.contains("internal")
                && !text.contains('-'),
            "{text}"
        );
    }
}

/// A reply in an Intern's thread that mentions someone else and not Zuse is
/// between people: it starts nothing, and the Intern's next request there
/// carries it as context with readable names. Mentioning Zuse, or no one,
/// still reaches the Intern; a task thread follows the same rule.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_reply_to_someone_else_in_a_intern_thread_is_context_not_a_request() {
    let (admin, pool, schema, slack, _calls) = fixture().await;
    link(&slack).await;
    publish_intern(&slack).await;
    let body = json!({"workspaceId":"ws-bob","zapperId":"team-bot","teamId":"T_WORKSPACE","channelId":"C_TASKS"});
    assert_eq!(
        request(
            &slack.clone().router(),
            "/v1/cloud/slack/zappers",
            Some(body)
        )
        .await
        .0,
        StatusCode::OK
    );
    let mut mention: Value = serde_json::from_str(MENTION).unwrap();
    mention["event"]["channel"] = json!("C_TASKS");
    ingress(&slack, &mention.to_string()).await;
    slack.work_once().await.unwrap();
    // The first request was delivered and is being followed; keep it out of
    // the way (a thread's next request waits only for earlier deliveries).
    sqlx::query("UPDATE zuse_rust_slack_jobs SET phase='poll',next_at=$1")
        .bind(now() + 3_600_000)
        .execute(&pool)
        .await
        .unwrap();
    let reply = |id: &str, ts: &str, text: &str, kind: &str| {
        let mut reply = mention.clone();
        reply["event_id"] = json!(id);
        reply["event"]["type"] = json!(kind);
        reply["event"]["channel_type"] = json!("channel");
        reply["event"]["thread_ts"] = mention["event"]["ts"].clone();
        reply["event"]["ts"] = json!(ts);
        reply["event"]["text"] = json!(text);
        reply
    };
    let people = reply(
        "Ev_PEOPLE",
        "1793296802.000001",
        "<@U0CH5P4HC5C> brooooo",
        "message",
    );
    assert!(
        slack
            .intern_event(&people, "U_ZUSE")
            .await
            .unwrap()
            .is_none()
    );
    ingress(&slack, &people.to_string()).await;
    assert_eq!(
        jobs(&slack).await,
        1,
        "a reply to someone else starts nothing"
    );
    // Zuse along with someone else is for Zuse (its `app_mention` copy).
    let both = reply(
        "Ev_BOTH",
        "1793296802.200001",
        "<@U0CH5P4HC5C> and <@U_ZUSE> what do you think?",
        "app_mention",
    );
    assert!(slack.intern_event(&both, "U_ZUSE").await.unwrap().is_some());
    // No mention: the conversation continues with the Intern.
    let next = reply(
        "Ev_NEXT",
        "1793296803.000001",
        "plain words for Zuse",
        "message",
    );
    ingress(&slack, &next.to_string()).await;
    assert_eq!(jobs(&slack).await, 2);
    slack.work_once().await.unwrap();
    let payload: String =
        sqlx::query_scalar("SELECT payload FROM zuse_rust_slack_jobs WHERE event_id='Ev_NEXT'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let e: Event = slack
        .open(&job_context("T_WORKSPACE", "Ev_NEXT"), &payload)
        .unwrap();
    let request = zuse_protocol::slack::InternRequest::parse(&e.text).unwrap();
    assert_eq!(request.text, "plain words for Zuse");
    assert_eq!(
        request.between_people,
        Some("@Ada Lovelace: @Ada Lovelace brooooo"),
        "only the reply between people, with names instead of Slack ids"
    );
    assert!(!e.text.contains("<@"), "no raw Slack id reaches the Intern");

    // A task thread: a reply to someone else doesn't continue the task.
    let mut task: Value = serde_json::from_str(&task_reply(
        "U_ADA",
        "<@U0CH5P4HC5C> nice",
        "1793296904.000001",
        "Ev_TASK_PEOPLE",
    ))
    .unwrap();
    assert!(super::http::followup(&task, "U_ZUSE").is_none());
    task["event"]["text"] = json!("nice");
    assert!(super::http::followup(&task, "U_ZUSE").is_some());
    finish(admin, pool, schema).await;
}
async fn grant_all_scopes(slack: &Slack) {
    sqlx::query("UPDATE zuse_rust_slack_installs SET granted_scopes=$1")
        .bind(BOT_SCOPES.join(","))
        .execute(&slack.pool)
        .await
        .unwrap();
}

/// A mention of the Intern linked to #tasks, run through its first pass;
/// the setStatus bodies it sent.
async fn intern_request_statuses(
    slack: &Slack,
    calls: &std::sync::Mutex<Vec<(String, Value)>>,
) -> Vec<Value> {
    publish_intern(slack).await;
    sqlx::query("INSERT INTO zuse_rust_slack_zappers(team_id,channel_id,channel_name,account_id,workspace_id,zapper_id) VALUES('T_WORKSPACE','C_TASKS','tasks','user-bob','ws-bob','team-bot')")
        .execute(&slack.pool)
        .await
        .unwrap();
    let mut mention: Value = serde_json::from_str(MENTION).unwrap();
    mention["event"]["channel"] = json!("C_TASKS");
    ingress(slack, &mention.to_string()).await;
    slack.work_once().await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT phase FROM zuse_rust_slack_jobs")
            .fetch_one(&slack.pool)
            .await
            .unwrap(),
        "enqueue"
    );
    calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(method, _)| method == "assistant.threads.setStatus")
        .map(|(_, body)| body.clone())
        .collect()
}

/// A request routed to an Intern keeps Slack's own loading status, shown
/// under the Intern's name and icon like its replies.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_intern_requests_loading_status_carries_its_name_and_icon() {
    let (admin, pool, schema, slack, calls) = fixture().await;
    link(&slack).await;
    grant_all_scopes(&slack).await;
    let statuses = intern_request_statuses(&slack, &calls).await;
    let working = statuses
        .iter()
        .find(|b| b["status"] == super::worker::WORKING)
        .expect("the loading status is set");
    assert_eq!(working["username"], "Team Bot");
    assert!(
        working["icon_url"]
            .as_str()
            .unwrap()
            .contains("/slack/avatars/")
    );
    assert!(working["loading_messages"].is_array());
    assert!(
        calls
            .lock()
            .unwrap()
            .iter()
            .all(|(method, _)| method != "chat.postMessage"),
        "no progress message of its own"
    );
    drop(slack);
    finish(admin, pool, schema).await;
}

/// Without `chat:write.customize` (an older install), an Intern's loading
/// status stays under the app's name and icon.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_intern_without_the_customize_scope_shows_the_apps_status() {
    let (admin, pool, schema, slack, calls) = fixture().await;
    link(&slack).await;
    sqlx::query("UPDATE zuse_rust_slack_installs SET granted_scopes=$1")
        .bind(
            BOT_SCOPES
                .iter()
                .filter(|scope| **scope != "chat:write.customize")
                .copied()
                .collect::<Vec<_>>()
                .join(","),
        )
        .execute(&pool)
        .await
        .unwrap();
    let statuses = intern_request_statuses(&slack, &calls).await;
    assert!(
        statuses
            .iter()
            .any(|b| b["status"] == super::worker::WORKING)
    );
    assert!(
        statuses
            .iter()
            .all(|b| b.get("username").is_none() && b.get("icon_url").is_none())
    );
    drop(slack);
    finish(admin, pool, schema).await;
}

/// 2026-12-21, Legion's #crypto: a mention woke the team computer, which
/// renewed its credential and reconnected; the just-started turn ended
/// `cancelled / turn-interrupted` and the thread got "The task could not
/// finish" with a warning. A turn the computer interrupted is sent again
/// once, under a new stable command id; only a second interruption fails,
/// and every failure reads by its cause (SLACK-18), never as a code.
#[test]
fn an_interrupted_request_is_sent_again_once_and_failures_read_by_cause() {
    use crate::intern_chat::{
        ACCESS_CHANGED, AGENT_SIGN_IN, INTERRUPTED, STOPPED, STOPPED_EARLY, TRY_AGAIN, TaskEnd,
        task_end,
    };
    let status = |execution: Option<&str>, delivery: &str, code: Option<&str>| json!({"executionState":execution,"deliveryState":delivery,"errorCode":code,"createdAt":1});
    let interrupted = status(Some("cancelled"), "applied", Some("turn-interrupted"));
    assert_eq!(task_end(&interrupted, false, false), TaskEnd::Requeue);
    assert_eq!(
        task_end(&interrupted, false, true),
        TaskEnd::Failed(INTERRUPTED)
    );
    // A person pressed Stop: theirs, never sent again.
    assert_eq!(
        task_end(&interrupted, true, false),
        TaskEnd::Failed(STOPPED)
    );
    for lost in [
        "runtime-process-lost",
        "runtime-execution-replaced",
        "runtime_lost",
    ] {
        for execution in ["failed", "outcome-unknown"] {
            let lost = status(Some(execution), "applied", Some(lost));
            assert_eq!(task_end(&lost, false, false), TaskEnd::Requeue, "{lost}");
            assert_eq!(task_end(&lost, false, true), TaskEnd::Failed(INTERRUPTED));
        }
    }
    let revoked = json!({"executionState":null,"deliveryState":"rejected","deliveryCategory":"organization-access-revoked"});
    assert_eq!(
        task_end(&revoked, false, false),
        TaskEnd::Failed(ACCESS_CHANGED)
    );
    assert_eq!(
        task_end(
            &status(Some("failed"), "applied", Some("auth_failed")),
            false,
            false
        ),
        TaskEnd::Failed(AGENT_SIGN_IN)
    );
    assert_eq!(
        task_end(&status(None, "expired", None), false, false),
        TaskEnd::Failed(TRY_AGAIN)
    );
    for code in ["harness_crash", "network", "unknown", "something-new"] {
        assert_eq!(
            task_end(&status(Some("failed"), "applied", Some(code)), false, false),
            TaskEnd::Failed(STOPPED_EARLY)
        );
    }
    for running in [
        status(Some("running"), "leased", None),
        status(Some("completed"), "applied", None),
    ] {
        assert_eq!(task_end(&running, false, false), TaskEnd::Going);
    }
    for text in [INTERRUPTED, STOPPED, STOPPED_EARLY, AGENT_SIGN_IN] {
        assert!(
            !text.contains('_') && !text.contains("could not finish"),
            "{text}"
        );
    }

    // The retry has its own stable command id, so a pass that runs twice
    // admits it once; questions from either send belong to the request.
    let mut e: Event = serde_json::from_value(json!({"team":"T1","id":"Ev1","channel":"C1","user":"U1","ts":"1.0","thread":"1.0","text":"hi"})).unwrap();
    let first = super::worker::request_command(&e);
    e.attempt = 1;
    let retry = super::worker::request_command(&e);
    assert_eq!(retry, format!("{first}-retry1"));
    assert_eq!(super::worker::request_command(&e), retry);
    assert!(super::worker::request_turn(
        "T1",
        "Ev1",
        &format!("{first}-message")
    ));
    assert!(super::worker::request_turn(
        "T1",
        "Ev1",
        &format!("{retry}-message")
    ));
    assert!(!super::worker::request_turn(
        "T1",
        "Ev2",
        &format!("{retry}-message")
    ));
    assert!(!super::worker::request_turn(
        "T1",
        "Ev1",
        &format!("{first}-retry-message")
    ));
    // Older servers read a queued job without the new fields.
    let saved = serde_json::to_value(&e).unwrap();
    assert_eq!(saved["attempt"], 1);
    let fresh: Event = serde_json::from_value(json!({"team":"T1","id":"Ev1","channel":"C1","user":"U1","ts":"1.0","thread":"1.0","text":"hi"})).unwrap();
    assert!(
        serde_json::to_value(&fresh)
            .unwrap()
            .get("attempt")
            .is_none()
    );
}

/// A Slack that records every call, GET query, JSON body or form alike, and
/// answers the file upload methods; `scope` off answers them `missing_scope`.
async fn file_slack(
    slack: Slack,
) -> (
    Slack,
    Arc<std::sync::Mutex<Vec<(String, Value)>>>,
    Arc<std::sync::atomic::AtomicBool>,
) {
    let calls = Arc::new(std::sync::Mutex::new(Vec::<(String, Value)>::new()));
    let scope = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let (observed, granted) = (calls.clone(), scope.clone());
    let mock = Router::new().route(
        "/{method}",
        axum::routing::any(
            move |axum::extract::Path(method): axum::extract::Path<String>,
                  uri: axum::http::Uri,
                  bytes: axum::body::Bytes| {
                let (calls, granted) = (observed.clone(), granted.clone());
                async move {
                    let form = |raw: &[u8]| {
                        Value::Object(
                            url::form_urlencoded::parse(raw)
                                .map(|(k, v)| (k.into_owned(), json!(v.into_owned())))
                                .collect(),
                        )
                    };
                    let body = serde_json::from_slice(&bytes).unwrap_or_else(|_| {
                        if bytes.is_empty() {
                            form(uri.query().unwrap_or("").as_bytes())
                        } else {
                            form(&bytes)
                        }
                    });
                    calls.lock().unwrap().push((method.clone(), body));
                    let scoped = granted.load(std::sync::atomic::Ordering::SeqCst);
                    axum::Json(match method.as_str() {
                        "files.getUploadURLExternal" | "files.completeUploadExternal"
                            if !scoped =>
                        {
                            json!({"ok":false,"error":"missing_scope"})
                        }
                        "files.getUploadURLExternal" => {
                            json!({"ok":true,"upload_url":"https://files.slack.com/upload/v1/F_CARD","file_id":"F_CARD"})
                        }
                        "conversations.info" => {
                            json!({"ok":true,"channel":{"name":"tasks","is_member":true,"is_private":false}})
                        }
                        "chat.postMessage" => json!({"ok":true,"ts":"1793296801.000001"}),
                        _ => json!({"ok":true}),
                    })
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(listener, mock).await.unwrap();
    });
    (
        Slack {
            api_origin: origin,
            ..slack
        },
        calls,
        scope,
    )
}

/// A cloud Intern linked to #tasks whose computer presents its own credential.
async fn linked_cloud_intern(slack: &Slack) {
    link(slack).await;
    grant_all_scopes(slack).await;
    publish_intern(slack).await;
    sqlx::query("UPDATE api_cloud_workspaces SET runtime_credential_hash=$1,request_config=request_config||$2 WHERE workspace_id='ws-bob'")
        .bind(hash("bob"))
        .bind(json!({"runtimeGeneration":1,"gatewayEpoch":1,"runtimeBootstrapReceipt":{"workspaceId":"ws-bob","generation":1,"gatewayEpoch":1},"runtimeCredentialExpiresAtMs":now()+600_000,"runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC}))
        .execute(&slack.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO zuse_rust_slack_zappers(team_id,channel_id,channel_name,account_id,workspace_id,zapper_id) VALUES('T_WORKSPACE','C_TASKS','tasks','user-bob','ws-bob','team-bot')")
        .execute(&slack.pool)
        .await
        .unwrap();
}

const RUNTIME_SLACK: &str = "/v1/cloud/workspaces/ws-bob/runtime/slack";

fn intern_request(request: Value, id: &str) -> Value {
    json!({"zapperId":"team-bot","request":request,"messageId":id})
}

fn called(calls: &std::sync::Mutex<Vec<(String, Value)>>, method: &str) -> Vec<Value> {
    calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(m, _)| m == method)
        .map(|(_, body)| body.clone())
        .collect()
}

/// An Intern's image reaches its thread through Slack's external upload: the
/// service hands out Slack's upload URL (the computer sends the bytes there
/// itself), then shares the file in the same thread as the text.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_intern_posts_an_image_in_a_thread_through_slacks_upload_url() {
    let (admin, pool, schema, slack, _) = fixture().await;
    let (slack, calls, _) = file_slack(slack).await;
    linked_cloud_intern(&slack).await;
    let app = slack.clone().router();
    let prepared = request_json(
        &app,
        RUNTIME_SLACK,
        intern_request(
            json!({"action":"prepareFiles","files":[{"name":"card.png","size":1024}]}),
            "",
        ),
    )
    .await;
    let upload = &prepared["uploads"][0];
    assert_eq!(
        upload["uploadUrl"],
        "https://files.slack.com/upload/v1/F_CARD"
    );
    assert_eq!(
        called(&calls, "files.getUploadURLExternal"),
        [json!({"filename":"card.png","length":"1024"})]
    );
    let ticket = upload["ticket"].as_str().unwrap().to_owned();

    // A ticket that wasn't handed out for this channel shares nothing.
    let (status, _) = request(
        &app,
        RUNTIME_SLACK,
        Some(intern_request(
            json!({"action":"post","text":"forged","uploads":["not-a-ticket"]}),
            "forged",
        )),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(called(&calls, "chat.postMessage").is_empty());

    let posted = request_json(
        &app,
        RUNTIME_SLACK,
        intern_request(
            json!({"action":"post","text":"Today's card","thread":"1793296900.000001","uploads":[ticket]}),
            "asked-1",
        ),
    )
    .await;
    assert_eq!(posted["posted"], true);
    assert_eq!(posted["files"], "posted");
    let text = called(&calls, "chat.postMessage");
    assert_eq!(text.len(), 1);
    assert_eq!(text[0]["thread_ts"], "1793296900.000001");
    let complete = called(&calls, "files.completeUploadExternal");
    assert_eq!(complete.len(), 1);
    assert_eq!(complete[0]["channel_id"], "C_TASKS");
    assert_eq!(complete[0]["thread_ts"], "1793296900.000001");
    let files: Value = serde_json::from_str(complete[0]["files"].as_str().unwrap()).unwrap();
    assert_eq!(files, json!([{"id":"F_CARD","title":"card.png"}]));
    drop(app);
    drop(slack);
    finish(admin, pool, schema).await;
}

/// An install from before `files:write` still posts the text: the upload is
/// answered with a note to reinstall, and Slack refusing a share posts that
/// note in the conversation.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_install_without_files_write_still_posts_the_text_with_a_reinstall_note() {
    let (admin, pool, schema, slack, _) = fixture().await;
    let (slack, calls, scope) = file_slack(slack).await;
    linked_cloud_intern(&slack).await;
    let app = slack.clone().router();
    let prepare = intern_request(
        json!({"action":"prepareFiles","files":[{"name":"card.png","size":1024}]}),
        "",
    );
    let need_reinstall = |reply: &Value| {
        assert_eq!(reply["files"], "needsReinstall", "{reply}");
        assert_eq!(
            reply["note"],
            zuse_protocol::slack::SLACK_FILES_NEED_REINSTALL
        );
        assert_eq!(reply["uploads"], json!([]));
    };

    // Recorded scopes lack it: Slack isn't asked at all.
    sqlx::query("UPDATE zuse_rust_slack_installs SET granted_scopes=replace(granted_scopes,',files:write','')")
        .execute(&pool)
        .await
        .unwrap();
    need_reinstall(&request_json(&app, RUNTIME_SLACK, prepare.clone()).await);
    assert!(called(&calls, "files.getUploadURLExternal").is_empty());

    // Recorded scopes are stale: Slack's `missing_scope` decides.
    grant_all_scopes(&slack).await;
    scope.store(false, std::sync::atomic::Ordering::SeqCst);
    need_reinstall(&request_json(&app, RUNTIME_SLACK, prepare.clone()).await);
    assert_eq!(called(&calls, "files.getUploadURLExternal").len(), 1);

    // The scope goes away between upload and share: the text is out, and the
    // note follows it in its conversation.
    scope.store(true, std::sync::atomic::Ordering::SeqCst);
    let ticket = request_json(&app, RUNTIME_SLACK, prepare).await["uploads"][0]["ticket"]
        .as_str()
        .unwrap()
        .to_owned();
    scope.store(false, std::sync::atomic::Ordering::SeqCst);
    let posted = request_json(
        &app,
        RUNTIME_SLACK,
        intern_request(
            json!({"action":"post","text":"Today's card","uploads":[ticket]}),
            "asked-1",
        ),
    )
    .await;
    assert_eq!(posted["posted"], true);
    assert_eq!(posted["files"], "needsReinstall");
    let posts = called(&calls, "chat.postMessage");
    assert_eq!(posts.len(), 2);
    assert_eq!(posts[0]["text"], "Today's card");
    assert_eq!(
        posts[1]["text"],
        zuse_protocol::slack::SLACK_FILES_NEED_REINSTALL
    );
    assert_eq!(posts[1]["thread_ts"], "1793296801.000001");
    drop(app);
    drop(slack);
    finish(admin, pool, schema).await;
}

/// Only images and common documents up to the cap, ten at most, get an
/// upload URL.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn files_outside_the_type_and_size_limits_get_no_upload_url() {
    let (admin, pool, schema, slack, _) = fixture().await;
    let (slack, calls, _) = file_slack(slack).await;
    linked_cloud_intern(&slack).await;
    let app = slack.clone().router();
    let too_many: Vec<Value> = (0..=zuse_protocol::slack::SLACK_FILES_PER_POST)
        .map(|i| json!({"name":format!("card-{i}.png"),"size":1}))
        .collect();
    for files in [
        json!([{"name":"card.png","size":zuse_protocol::slack::SLACK_FILE_BYTES + 1}]),
        json!([{"name":"tool.exe","size":10}]),
        json!([{"name":"../card.png","size":10}]),
        json!([]),
        Value::Array(too_many),
    ] {
        let (status, reply) = request(
            &app,
            RUNTIME_SLACK,
            Some(intern_request(
                json!({"action":"prepareFiles","files":files}),
                "",
            )),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{files} {reply}");
    }
    assert!(called(&calls, "files.getUploadURLExternal").is_empty());
    drop(app);
    drop(slack);
    finish(admin, pool, schema).await;
}
