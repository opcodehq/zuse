//! The whole path against a stand-in Discord: REST calls are recorded, and a
//! scripted gateway hands out messages.
use super::*;
use crate::auth::Principal;
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use futures::{SinkExt, StreamExt};
use sqlx::postgres::PgPoolOptions;
use std::{collections::HashMap, sync::Mutex};
use tokio_tungstenite::tungstenite::Message;
use tower::ServiceExt;

const BOT: &str = "900";
const GUILD: &str = "500";
type Calls = Arc<Mutex<Vec<(String, String, Value)>>>;

#[derive(Default)]
struct OneObject {
    key: String,
    bytes: Vec<u8>,
}
#[async_trait::async_trait]
impl crate::objects::Objects for OneObject {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, ApiError> {
        Ok((!self.key.is_empty() && key == self.key).then(|| self.bytes.clone()))
    }
    async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), ApiError> {
        assert_eq!(key, self.key);
        assert_eq!(bytes, self.bytes);
        Ok(())
    }
}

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
}
struct Fixture {
    admin: PgPool,
    pool: PgPool,
    schema: String,
    discord: Discord,
    calls: Calls,
}
impl Fixture {
    async fn new() -> Self {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL")
            .expect("explicit localhost PostgreSQL URL required");
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("127.0.0.1" | "localhost")
        ));
        let admin = PgPool::connect(&url).await.unwrap();
        let schema = format!("discord_{}", uuid::Uuid::new_v4().simple());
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
            include_str!("../../tests/fixtures/transcript.sql"),
            crate::jobs::MIGRATION,
            crate::runtime::mailbox::MIGRATION,
            include_str!("../../migrations/0092_zapper_snapshots.sql"),
            include_str!("../../migrations/0094_zapper_threads.sql"),
            MIGRATION,
            // Applying it again must change nothing.
            MIGRATION,
        ] {
            sqlx::raw_sql(sql).execute(&pool).await.unwrap();
        }
        let key = B64.encode([27; 32]);
        let signing = ed25519_dalek::SigningKey::from_bytes(&[26; 32]);
        let jwk = json!({"kty":"OKP","crv":"Ed25519","d":B64.encode([26;32]),"x":B64.encode(signing.verifying_key().as_bytes())});
        let runtime = crate::runtime::RuntimeControl::from_pool(
            pool.clone(),
            MasterKey::parse(&key).unwrap(),
            crate::tickets::TicketSigner::from_jwk(&jwk.to_string(), "https://api-rust.zuse.sh")
                .unwrap(),
        );
        let master = MasterKey::parse(&key).unwrap();
        for intern in ["scout", "other"] {
            let snapshot = json!({"zapper":{"id":intern,"revision":1,"config":{
                "name":"Scout","purpose":"Help","homeDeviceId":"cloud","repositories":[],
                "coordinatorModel":{"harness":"claude-code","model":null},"workerDeviceId":"cloud",
                "maxConcurrentWorkers":4,"maxFollowups":2},
                "status":"active","coordinatorChatId":"coordinator","previousCoordinatorChats":[],"workers":[],"decisions":[]},
                "files":[],"events":[]});
            let sealed = master
                .seal_api(
                    &format!("zapper-snapshot\nuser-bob\nws-bob\n{intern}"),
                    &snapshot.to_string(),
                )
                .unwrap();
            sqlx::query("INSERT INTO zuse_rust_zapper_snapshots VALUES('ws-bob',$1,$2,1)")
                .bind(intern)
                .bind(sealed)
                .execute(&pool)
                .await
                .unwrap();
        }
        let calls: Calls = Default::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api_origin = format!("http://{}", listener.local_addr().unwrap());
        let mock = Router::new().fallback(rest).with_state(calls.clone());
        tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
        let http = reqwest::Client::new();
        let transport: Arc<dyn transport::DiscordTransport> = Arc::new(
            transport::HttpTransport::new(http.clone(), api_origin.clone()),
        );
        let discord = Discord {
            app: AppState {
                store: crate::store::Store::from_pool(pool.clone()).with_transcripts(
                    Arc::new(OneObject::default()),
                    MasterKey::parse(&key).unwrap(),
                ),
                identity: Arc::new(Identity),
                organizations_enabled: true,
                runtime: Some(Arc::new(runtime)),
                gateway: Arc::new(crate::gateway::Hub::default()),
            },
            pool: pool.clone(),
            locks: crate::db::session_lock::SessionLocks::shared(&pool),
            lock_key: Default::default(),
            master: Arc::new(master),
            http,
            api_origin,
            transport,
            gateway_origin: "ws://127.0.0.1:1".into(),
            shared: None,
            holder: "here".into(),
        };
        Self {
            admin,
            pool,
            schema,
            discord,
            calls,
        }
    }
    async fn finish(self) {
        self.pool.close().await;
        sqlx::raw_sql(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .execute(&self.admin)
            .await
            .unwrap();
    }
    async fn change(&self, intern: &str, mut body: Value) -> (StatusCode, Value) {
        body["workspaceId"] = json!("ws-bob");
        body["zapperId"] = json!(intern);
        let response = self
            .discord
            .clone()
            .router()
            .oneshot(
                Request::post("/v1/cloud/discord/zappers")
                    .header("authorization", "Bearer bob")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or_default())
    }
    async fn connect(&self) -> Value {
        let (status, view) = self
            .change("scout", json!({"action":"connect","token":" Bot good "}))
            .await;
        assert_eq!(status, StatusCode::OK, "{view}");
        view
    }
    /// Link Discord user `7` to Bob.
    async fn link(&self) {
        sqlx::query(
            "INSERT INTO zuse_rust_discord_members VALUES('user-bob','7','user-bob','Ada')",
        )
        .execute(&self.pool)
        .await
        .unwrap();
    }
    /// Run the next step whatever its backoff.
    async fn step(&self) -> bool {
        sqlx::query("UPDATE zuse_rust_discord_jobs SET next_at=0")
            .execute(&self.pool)
            .await
            .unwrap();
        self.discord.work_once().await.unwrap()
    }
    async fn phase(&self, id: &str) -> String {
        sqlx::query_scalar("SELECT phase FROM zuse_rust_discord_jobs WHERE event_id=$1")
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
    async fn event(&self, id: &str) -> Event {
        let payload: String =
            sqlx::query_scalar("SELECT payload FROM zuse_rust_discord_jobs WHERE event_id=$1")
                .bind(id)
                .fetch_one(&self.pool)
                .await
                .unwrap();
        self.discord.open(&job_context(BOT, id), &payload).unwrap()
    }
    fn posted(&self) -> Vec<(String, Value)> {
        let calls = self.calls.lock().unwrap();
        calls
            .iter()
            .filter(|(method, path, _)| method == "POST" && path.ends_with("/messages"))
            .map(|(_, path, body)| (path.clone(), body.clone()))
            .collect()
    }
}
/// Discord's REST API, as far as this module uses it.
async fn rest(
    axum::extract::State(calls): axum::extract::State<Calls>,
    request: Request<Body>,
) -> (StatusCode, axum::Json<Value>) {
    let method = request.method().to_string();
    let path = request.uri().path().to_owned();
    let token = request
        .headers()
        .get("authorization")
        .map(|value| value.to_str().unwrap().to_owned());
    let bytes = to_bytes(request.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let body = serde_json::from_slice(&bytes).unwrap_or_default();
    calls
        .lock()
        .unwrap()
        .push((method.clone(), path.clone(), body));
    // Webhooks and interactions carry their token in the address.
    let open = ["/webhooks/", "/interactions/", "/oauth2/"];
    let known = matches!(token.as_deref(), Some("Bot good" | "Bearer person"))
        || (token.is_none() && open.iter().any(|at| path.starts_with(at)));
    if !known {
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(json!({"code":0,"message":"401: Unauthorized"})),
        );
    }
    let answer = match (method.as_str(), path.as_str()) {
        ("GET", "/users/@me") if token.as_deref() == Some("Bearer person") => {
            json!({"id":"7","username":"ada","global_name":"Ada"})
        }
        ("POST", "/oauth2/token") => {
            json!({"access_token":"person","guild":{"id":GUILD,"name":"Workshop"}})
        }
        ("POST", "/guilds/500/roles") => {
            let n = calls.lock().unwrap().iter().filter(|c| c.1 == path).count();
            json!({"id":format!("r{n}")})
        }
        ("POST", "/channels/60/webhooks") => {
            let n = calls.lock().unwrap().iter().filter(|c| c.1 == path).count();
            json!({"id":format!("w{n}"),"token":"hook"})
        }
        ("GET", "/channels/1001") => {
            json!({"id":"1001","type":11,"name":"fix it","parent_id":"60"})
        }
        ("GET", "/channels/1001/messages") => json!([
            {"type":0,"content":"The cache was stale.","author":{"username":"Scout"}},
            {"type":21,"content":"","author":{"username":"ada"},
                "referenced_message":{"content":"fix it","author":{"username":"ada","global_name":"Ada"}}},
        ]),
        ("GET", "/users/@me") => {
            json!({"id":BOT,"username":"scout-bot","bot":true,"avatar":null})
        }
        ("GET", "/applications/@me") => json!({"id":"901","flags":4}),
        ("PATCH", "/applications/@me") => json!({"id":"901","flags":4 | (1 << 19)}),
        ("GET", "/channels/60") => json!({"id":"60","type":0,"name":"web"}),
        ("GET", "/channels/61") => json!({"id":"61","type":2,"name":"Voice"}),
        ("POST", path) if path.ends_with("/threads") => {
            json!({"id":path.split('/').nth(4).unwrap()})
        }
        ("PATCH", "/channels/1001/messages/deleted") => {
            return (
                StatusCode::NOT_FOUND,
                axum::Json(json!({"code":10008,"message":"Unknown Message"})),
            );
        }
        _ => json!({"id":"2000"}),
    };
    (StatusCode::OK, axum::Json(answer))
}
fn message(id: &str, channel: &str, user: &str, text: &str, mention: bool) -> Value {
    let mentions = if mention {
        json!([{"id":BOT,"username":"scout-bot"}])
    } else {
        json!([])
    };
    json!({"id":id,"channel_id":channel,"guild_id":GUILD,"type":0,"content":text,"mentions":mentions,
        "author":{"id":user,"username":"ada","global_name":"Ada"},"member":{"nick":null},"attachments":[]})
}
fn direct(id: &str, user: &str, text: &str) -> Value {
    let mut direct = message(id, "70", user, text, false);
    direct.as_object_mut().unwrap().remove("guild_id");
    direct
}

#[test]
fn only_people_start_requests() {
    let text = format!("<@{BOT}> ask <@8> about it");
    let mut spoken = message("1", "60", "7", &text, true);
    spoken["mentions"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"8","global_name":"Sam\nLee"}));
    let event = gateway::request(&spoken, BOT, &[]).unwrap();
    assert_eq!(event.text, "ask @Sam Lee about it");
    assert!(event.addressed);
    for (key, value) in [("webhook_id", json!("5")), ("type", json!(7))] {
        let mut other = spoken.clone();
        other[key] = value;
        assert!(gateway::request(&other, BOT, &[]).is_none(), "{key}");
    }
    let mut bot = spoken.clone();
    bot["author"]["bot"] = json!(true);
    assert!(gateway::request(&bot, BOT, &[]).is_none());
    // Without the message content intent, other messages arrive blank.
    assert!(gateway::request(&message("2", "60", "7", "", false), BOT, &[]).is_none());
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_token_gives_one_intern_its_bot() {
    let f = Fixture::new().await;
    let (status, error) = f
        .change("scout", json!({"action":"connect","token":"bad"}))
        .await;
    assert_eq!(
        (status, &error["error"]),
        (StatusCode::BAD_REQUEST, &json!("discord_token_invalid"))
    );
    let view = f.connect().await;
    assert_eq!(view["bot"]["name"], "scout-bot");
    assert_eq!(view["bot"]["status"], "connecting");
    assert_eq!(view["bot"]["readsThreads"], true);
    let invite = view["bot"]["inviteUrl"].as_str().unwrap();
    assert!(invite.contains("client_id=901") && invite.contains("scope=bot"));
    assert!(!view.to_string().contains("good"), "the token stays here");
    let sealed: String = sqlx::query_scalar("SELECT credentials FROM zuse_rust_discord_bots")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert!(!sealed.contains("good"));
    {
        let calls = f.calls.lock().unwrap();
        let body = |path: &str| {
            let call = calls
                .iter()
                .find(|(method, at, _)| method == "PATCH" && at == path);
            call.unwrap().2.clone()
        };
        // The flags it had stay on beside the one being added.
        assert_eq!(body("/applications/@me")["flags"], 4 | (1 << 19));
        let avatar = body("/users/@me")["avatar"].as_str().unwrap().to_owned();
        assert!(avatar.starts_with("data:image/png;base64,"));
    }
    let (status, error) = f
        .change("other", json!({"action":"connect","token":"good"}))
        .await;
    assert_eq!(
        (status, &error["error"]),
        (
            StatusCode::CONFLICT,
            &json!("discord_bot_already_connected")
        )
    );
    // The same Intern may paste its token again.
    f.connect().await;
    let (_, view) = f.change("scout", json!({"action":"disconnect"})).await;
    assert!(view["bot"].is_null());
    f.finish().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_code_links_an_account_once_and_only_in_a_direct_message() {
    let f = Fixture::new().await;
    f.connect().await;
    let (_, view) = f.change("scout", json!({"action":"pair"})).await;
    let code = view["pairing"]["code"].as_str().unwrap().to_owned();
    let linked = || async {
        sqlx::query_scalar::<_, String>("SELECT user_id FROM zuse_rust_discord_members")
            .fetch_all(&f.pool)
            .await
            .unwrap()
    };
    // Posted in a channel, the code is text from someone unknown.
    let said = message("1001", "60", "666", &format!("<@{BOT}> {code}"), true);
    assert!(f.discord.admit(BOT, &said).await.unwrap());
    while f.phase("1001").await != "done" {
        assert!(f.step().await);
    }
    assert!(linked().await.is_empty());
    let refusal = f.posted().pop().unwrap().1;
    assert!(
        refusal["content"]
            .as_str()
            .unwrap()
            .contains("linked Zuse accounts")
    );
    assert_eq!(refusal["message_reference"]["message_id"], "1001");

    f.discord
        .admit(BOT, &direct("1002", "7", &code.to_lowercase()))
        .await
        .unwrap();
    f.discord
        .admit(BOT, &direct("1003", "8", &code))
        .await
        .unwrap();
    while f.phase("1003").await != "done" || f.phase("1002").await != "done" {
        assert!(f.step().await);
    }
    assert_eq!(linked().await, ["7"]);
    let (_, view) = f.change("scout", json!({"action":"unpair"})).await;
    assert!(view["member"].is_null());
    f.finish().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_mention_opens_a_thread_and_its_answer_returns_there() {
    let f = Fixture::new().await;
    f.connect().await;
    f.link().await;
    let asked = message("1001", "60", "7", &format!("<@{BOT}> is it up?"), true);
    assert!(f.discord.admit(BOT, &asked).await.unwrap());
    // A replay after a reconnect is the same request.
    assert!(!f.discord.admit(BOT, &asked).await.unwrap());
    // Talk the bot was not part of is not stored at all.
    let chatter = message("1002", "60", "7", "lunch?", false);
    assert!(!f.discord.admit(BOT, &chatter).await.unwrap());
    assert!(f.step().await);
    assert_eq!(f.phase("1001").await, "enqueue");
    let event = f.event("1001").await;
    assert_eq!(event.session.as_deref(), Some("coordinator"));
    assert_eq!(event.reply_channel.as_deref(), Some("1001"));
    let request = zuse_protocol::slack::InternRequest::parse(&event.text).unwrap();
    assert_eq!(request.service, zuse_protocol::slack::Service::Discord);
    assert_eq!(
        (request.author, request.channel_name, request.text),
        ("Ada", Some("web"), "is it up?")
    );

    // In that thread the bot needs no mention, and ignores unlinked people.
    let stranger = message("1003", "1001", "8", "what is this?", false);
    assert!(f.discord.admit(BOT, &stranger).await.unwrap());
    sqlx::query("UPDATE zuse_rust_discord_jobs SET phase='poll' WHERE event_id='1001'")
        .execute(&f.pool)
        .await
        .unwrap();
    let before = f.posted().len();
    sqlx::query(
        "UPDATE zuse_rust_discord_jobs SET next_at=CASE event_id WHEN '1003' THEN 0 ELSE $1 END",
    )
    .bind(now() + 60_000)
    .execute(&f.pool)
    .await
    .unwrap();
    assert!(f.discord.work_once().await.unwrap());
    assert_eq!(f.phase("1003").await, "done");
    assert_eq!(f.posted().len(), before);

    // A long answer takes over the progress message, then continues below.
    let mut event = f.event("1001").await;
    event.progress_message = Some("2000".into());
    event.result = Some(format!("{}\n@everyone done", "word ".repeat(500)));
    f.discord.save(BOT, &event, "finish", 0).await.unwrap();
    assert!(f.step().await);
    assert_eq!(f.phase("1001").await, "done");
    {
        let calls = f.calls.lock().unwrap();
        assert!(
            calls.iter().any(
                |(method, path, _)| method == "PATCH" && path == "/channels/1001/messages/2000"
            )
        );
    }
    let posted = f.posted();
    assert_eq!(posted.len(), before + 1);
    let (path, body) = posted.last().unwrap();
    assert_eq!(path, "/channels/1001/messages");
    assert!(body["content"].as_str().unwrap().contains("@everyone"));
    assert_eq!(body["allowed_mentions"], json!({"parse":[]}));

    // A deleted progress message does not lose the answer.
    event.progress_message = Some("deleted".into());
    event.result = Some("Yes.".into());
    event.sent = 0;
    f.discord.save(BOT, &event, "finish", 0).await.unwrap();
    assert!(f.step().await);
    assert_eq!(f.posted().last().unwrap().1["content"], "Yes.");
    f.finish().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_worker_report_is_answered_where_its_work_was_asked_for() {
    let f = Fixture::new().await;
    f.connect().await;
    f.link().await;
    let asked = message("1001", "60", "7", &format!("<@{BOT}> fix it"), true);
    f.discord.admit(BOT, &asked).await.unwrap();
    assert!(f.step().await);
    sqlx::raw_sql("CREATE TABLE IF NOT EXISTS zuse_rust_task_command_execution(workspace_id text,session_id text,message_id text,created_at bigint)").execute(&f.pool).await.unwrap();
    sqlx::query("INSERT INTO zuse_rust_task_command_execution(workspace_id,session_id,message_id,created_at) VALUES('ws-bob','coordinator',$1,1)")
        .bind(format!("{}-message", command_id(BOT, "1001"))).execute(&f.pool).await.unwrap();
    sqlx::query("INSERT INTO zuse_rust_zapper_threads VALUES('ws-alice','ws-bob','coordinator','scout','worker','Worker',2)").execute(&f.pool).await.unwrap();
    for _ in 0..2 {
        crate::runtime::intern_threads::queue_worker_replies(
            &f.pool,
            &f.discord.master,
            "ws-alice",
            "turn:completed",
            "zapper-report-1-message",
            now(),
        )
        .await
        .unwrap();
    }
    let reports: Vec<String> =
        sqlx::query_scalar("SELECT event_id FROM zuse_rust_discord_jobs WHERE phase='poll'")
            .fetch_all(&f.pool)
            .await
            .unwrap();
    assert_eq!(reports.len(), 1);
    let report = f.event(&reports[0]).await;
    assert_eq!(report.reply_channel.as_deref(), Some("1001"));
    // Work started from Zuse itself stays out of Discord.
    sqlx::query("UPDATE zuse_rust_task_command_execution SET message_id='typed'")
        .execute(&f.pool)
        .await
        .unwrap();
    crate::runtime::intern_threads::queue_worker_replies(
        &f.pool,
        &f.discord.master,
        "ws-alice",
        "again",
        "other",
        now(),
    )
    .await
    .unwrap();
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM zuse_rust_discord_jobs WHERE phase='poll'")
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(count, 1);
    f.finish().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_request_reaches_the_coordinator_queue_once() {
    let f = Fixture::new().await;
    for sql in [
        include_str!("../../migrations/0011_transcript_heads.sql"),
        include_str!("../../migrations/0016_task_history.sql"),
        crate::runtime::allocation::MIGRATION,
        include_str!("../../tests/fixtures/creation.sql"),
        include_str!("../../migrations/0009_computers.sql"),
        include_str!("../../migrations/0008_launch_assets.sql"),
        include_str!("../../migrations/0015_github.sql"),
        include_str!("../../migrations/0017_account_events.sql"),
        crate::runtime::task_commands::MIGRATION,
        crate::runtime::messages::MIGRATION,
    ] {
        sqlx::raw_sql(sql).execute(&f.pool).await.unwrap();
    }
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=$1 WHERE workspace_id='ws-bob'")
        .bind(
            json!({"agent":"claude-code","commandDeliveryMode":"server-admitted-v2",
            "rustCommandAdmissionVersion":2,"rustCommandMailboxEnabled":true,
            "rustSessionCommandVersion":1,
            "runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC}),
        )
        .execute(&f.pool)
        .await
        .unwrap();
    let at = now();
    sqlx::query("INSERT INTO api_cloud_billing_periods(period_id,account_id,status,currency,period_start,period_end,included_provider_cost_micros,markup_basis_points,overage_cap_micros) VALUES('period','user-bob','active','USD',$1,$2,1000000000,0,1000000000)")
        .bind(at - 1000).bind(at + 86_400_000).execute(&f.pool).await.unwrap();
    let policy = json!({
        "agent": "claude-code",
        "runtimeMode": zuse_protocol::cloud::CloudRuntimeMode::Auto,
        "initialModel": "claude-sonnet-4-6",
        "reasoning": null,
        "modelOptions": {},
        "catalog": zuse_protocol::cloud_catalog::CloudAgentModels {
            id: zuse_protocol::HarnessId::ClaudeCode,
            name: "Claude Code".into(),
            default_model: "claude-sonnet-4-6".into(),
            models: vec![],
        },
    });
    let sealed_policy = f
        .discord
        .master
        .seal_api(
            "task-command-v2:user-bob:ws-bob::policy:1",
            &policy.to_string(),
        )
        .unwrap();
    sqlx::raw_sql("INSERT INTO zuse_rust_control_owners VALUES('workspace','ws-bob','rust',1,1) ON CONFLICT DO NOTHING")
        .execute(&f.pool).await.unwrap();
    sqlx::query("INSERT INTO zuse_rust_task_command_policies(workspace_id,owner_id,policy_revision,ciphertext,created_at,updated_at) VALUES('ws-bob','user-bob',1,$1,1,1)")
        .bind(sealed_policy)
        .execute(&f.pool)
        .await
        .unwrap();
    sqlx::raw_sql("INSERT INTO zuse_rust_task_command_sessions(workspace_id,session_id,thread_id,state,created_at) VALUES('ws-bob','coordinator','chat-bob','active',1)")
        .execute(&f.pool).await.unwrap();
    f.connect().await;
    f.link().await;
    f.discord
        .admit(BOT, &direct("1001", "7", "is it up?"))
        .await
        .unwrap();
    assert!(f.step().await);
    assert!(f.step().await);
    assert_eq!(
        f.phase("1001").await,
        "poll",
        "{:?}",
        f.event("1001").await.result
    );
    // A crash after queueing repeats the step without asking twice.
    sqlx::query("UPDATE zuse_rust_discord_jobs SET phase='enqueue'")
        .execute(&f.pool)
        .await
        .unwrap();
    assert!(f.step().await);
    let queued: Vec<String> =
        sqlx::query_scalar("SELECT queue_id FROM zuse_rust_task_command_queue")
            .fetch_all(&f.pool)
            .await
            .unwrap();
    assert_eq!(queued, [command_id(BOT, "1001")]);
    assert!(f.event("1001").await.acknowledged);
    assert!(f.posted().is_empty(), "👀 reaction replaces progress text");
    f.finish().await;
}

type Socket = tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>;
async fn dial(listener: &tokio::net::TcpListener) -> (Socket, Value) {
    // Port scanners on a developer's machine also knock here.
    let mut socket = loop {
        let (stream, _) = tokio::time::timeout(Duration::from_secs(20), listener.accept())
            .await
            .expect("the bot dials in")
            .unwrap();
        if let Ok(socket) = tokio_tungstenite::accept_async(stream).await {
            break socket;
        }
    };
    say(
        &mut socket,
        json!({"op":10,"d":{"heartbeat_interval":30000}}),
    )
    .await;
    let Message::Text(hello) = socket.next().await.unwrap().unwrap() else {
        panic!("a text frame")
    };
    (socket, serde_json::from_str(&hello).unwrap())
}
async fn say(socket: &mut Socket, frame: Value) {
    socket.send(Message::Text(frame.to_string())).await.unwrap();
}
async fn until(f: &Fixture, sql: &str) {
    for _ in 0..200 {
        if sqlx::query_scalar::<_, bool>(sql)
            .fetch_one(&f.pool)
            .await
            .unwrap()
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never true: {sql}");
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn the_gateway_resumes_after_a_drop_and_stops_on_a_dead_token() {
    let mut f = Fixture::new().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("ws://{}", listener.local_addr().unwrap());
    f.discord.gateway_origin = origin.clone();
    f.connect().await;
    let mut running = HashMap::new();
    f.discord.hold_gateways(&mut running).await.unwrap();
    assert_eq!(running.len(), 1);
    // Another replica leaves a bot that is held alone.
    let mut elsewhere = f.discord.clone();
    elsewhere.holder = "elsewhere".into();
    let mut none = HashMap::new();
    elsewhere.hold_gateways(&mut none).await.unwrap();
    assert!(none.is_empty());

    let (mut socket, hello) = dial(&listener).await;
    assert_eq!(
        (&hello["op"], &hello["d"]["token"]),
        (&json!(2), &json!("good"))
    );
    assert_eq!(hello["d"]["intents"], (1 << 9) | (1 << 12) | (1 << 15));
    say(
        &mut socket,
        json!({"op":0,"s":1,"t":"READY","d":{"session_id":"s1","resume_gateway_url":origin}}),
    )
    .await;
    until(
        &f,
        "SELECT status='online' AND resume IS NOT NULL FROM zuse_rust_discord_bots",
    )
    .await;
    let asked = message("1001", "60", "7", &format!("<@{BOT}> hi"), true);
    say(
        &mut socket,
        json!({"op":0,"s":2,"t":"MESSAGE_CREATE","d":asked}),
    )
    .await;
    until(&f, "SELECT count(*)=1 FROM zuse_rust_discord_jobs").await;
    drop(socket);

    let (mut socket, hello) = dial(&listener).await;
    assert_eq!(hello["op"], 6);
    assert_eq!(
        (&hello["d"]["session_id"], &hello["d"]["seq"]),
        (&json!("s1"), &json!(2))
    );
    socket
        .close(Some(tokio_tungstenite::tungstenite::protocol::CloseFrame {
            code: 4004.into(),
            reason: "Authentication failed.".into(),
        }))
        .await
        .unwrap();
    until(
        &f,
        "SELECT status='token_invalid' FROM zuse_rust_discord_bots",
    )
    .await;
    f.discord.hold_gateways(&mut running).await.unwrap();
    assert!(running.is_empty());
    // A new token brings it back.
    f.connect().await;
    f.discord.hold_gateways(&mut running).await.unwrap();
    assert_eq!(running.len(), 1);
    drop(running);
    f.finish().await;
}

impl Fixture {
    /// The shared bot, in server `GUILD` with both Interns, and Ada linked.
    async fn share(&mut self) {
        self.discord.shared = Some(Arc::new(shared::Config {
            token: "good".into(),
            client_id: "901".into(),
            client_secret: "secret".into(),
            redirect_uri: "https://cloud.test/discord/oauth/callback".into(),
        }));
        self.discord.ensure_shared().await.unwrap();
        for intern in ["scout", "other"] {
            let sealed: String = sqlx::query_scalar(
                "SELECT sealed FROM zuse_rust_zapper_snapshots WHERE zapper_id=$1",
            )
            .bind(intern)
            .fetch_one(&self.pool)
            .await
            .unwrap();
            if intern == "other" {
                let context = "zapper-snapshot\nuser-bob\nws-bob\nother";
                let mut snapshot: Value = serde_json::from_slice(
                    &self.discord.master.open_api(context, &sealed).unwrap(),
                )
                .unwrap();
                snapshot["zapper"]["config"]["name"] = json!("Builder");
                let sealed = self
                    .discord
                    .master
                    .seal_api(context, &snapshot.to_string())
                    .unwrap();
                sqlx::query(
                    "UPDATE zuse_rust_zapper_snapshots SET sealed=$1 WHERE zapper_id='other'",
                )
                .bind(sealed)
                .execute(&self.pool)
                .await
                .unwrap();
            }
        }
    }
    async fn serve(&mut self) {
        self.share().await;
        sqlx::query("INSERT INTO zuse_rust_discord_servers VALUES($1,$2,'user-bob','Workshop')")
            .bind(GUILD)
            .bind(BOT)
            .execute(&self.pool)
            .await
            .unwrap();
        self.link().await;
        for intern in ["scout", "other"] {
            let (status, view) = self
                .change(intern, json!({"action":"place","guildId":GUILD,"on":true}))
                .await;
            assert_eq!(status, StatusCode::OK, "{view}");
        }
    }
    async fn jobs(&self) -> Vec<(String, Option<String>)> {
        sqlx::query_as("SELECT event_id,zapper_id FROM zuse_rust_discord_jobs ORDER BY sequence")
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }
    fn called(&self, method: &str, path: &str) -> Vec<Value> {
        let calls = self.calls.lock().unwrap();
        calls
            .iter()
            .filter(|(m, at, _)| m == method && at == path)
            .map(|(_, _, body)| body.clone())
            .collect()
    }
    async fn browse(&self, request: Request<Body>) -> axum::response::Response {
        self.discord
            .clone()
            .router()
            .oneshot(request)
            .await
            .unwrap()
    }
}
/// `@Scout` is role r1 and `@Builder` role r2.
fn tag(id: &str, channel: &str, user: &str, text: &str, roles: &[&str]) -> Value {
    let mut message = message(id, channel, user, text, false);
    message["mention_roles"] = json!(roles);
    message
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn connecting_takes_a_browser_and_a_confirmation() {
    let mut f = Fixture::new().await;
    let (status, _) = f
        .change("scout", json!({"action":"begin","install":true}))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no shared bot here");
    f.share().await;
    let (_, view) = f
        .change("scout", json!({"action":"begin","install":true}))
        .await;
    let url = view["url"].as_str().unwrap();
    let state = url
        .strip_prefix("https://cloud.test/discord/oauth/start?state=")
        .unwrap()
        .to_owned();
    let start = || {
        Request::get(format!("/discord/oauth/start?state={state}"))
            .body(Body::empty())
            .unwrap()
    };
    let response = f.browse(start()).await;
    assert_eq!(response.status(), StatusCode::OK);
    // Post with the Origin a browser sends for this page's own form (Fetch: a
    // `no-referrer` page posts `Origin: null`), and let the form's redirect
    // reach Discord. Prod 2026-12-18: every real Connect failed with
    // `discord_oauth_origin_mismatch` while a hand-picked Origin passed here.
    let browser_origin = match response
        .headers()
        .get("referrer-policy")
        .and_then(|v| v.to_str().ok())
    {
        Some("no-referrer") => "null",
        _ => "https://cloud.test",
    };
    assert!(
        response.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("form-action 'self' https://discord.com")
    );
    let cookie = response.headers()["set-cookie"].to_str().unwrap();
    let cookie = cookie.split(';').next().unwrap().to_owned();
    assert_eq!(f.browse(start()).await.status(), StatusCode::UNAUTHORIZED);
    let authorize = |origin: &str, cookie: &str| {
        Request::post("/discord/oauth/authorize")
            .header("origin", origin)
            .header("cookie", cookie)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from(format!("state={state}")))
            .unwrap()
    };
    for (origin, cookie) in [
        ("https://evil.test", cookie.as_str()),
        ("https://cloud.test", "zuse_discord=someone-else"),
    ] {
        let response = f.browse(authorize(origin, cookie)).await;
        assert!(response.status().is_client_error());
    }
    let response = f.browse(authorize(browser_origin, &cookie)).await;
    let to = response.headers()["location"].to_str().unwrap();
    assert!(
        to.starts_with("https://discord.com/oauth2/authorize?"),
        "{to}"
    );
    assert!(to.contains("scope=bot+identify") && to.contains("permissions=310043020352"));
    let response = f
        .browse(
            Request::get(format!(
                "/discord/oauth/callback?state={state}&code=c&guild_id=666"
            ))
            .header("cookie", &cookie)
            .body(Body::empty())
            .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    // Nothing is connected until the Zuse account says so.
    let count = || async {
        sqlx::query_scalar::<_, i64>("SELECT (SELECT count(*) FROM zuse_rust_discord_members)+(SELECT count(*) FROM zuse_rust_discord_servers)")
            .fetch_one(&f.pool).await.unwrap()
    };
    assert_eq!(count().await, 0);
    let (_, view) = f.change("scout", json!({"action":"unpair"})).await;
    let pending = &view["shared"]["pending"];
    assert_eq!(
        (&pending["user"], &pending["server"]),
        (&json!("Ada"), &json!("Workshop"))
    );
    let (status, view) = f
        .change(
            "scout",
            json!({"action":"confirm","pendingId":pending["id"],"accept":true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["member"], "Ada");
    assert_eq!(
        view["shared"],
        json!({"servers":[{"id":GUILD,"name":"Workshop","tag":"Scout"}],"pending":null})
    );
    let role = f.called("POST", "/guilds/500/roles").remove(0);
    assert_eq!(
        role,
        json!({"name":"Scout","mentionable":true,"permissions":"0"})
    );
    let (_, view) = f
        .change(
            "scout",
            json!({"action":"place","guildId":GUILD,"on":false}),
        )
        .await;
    assert!(view["shared"]["servers"][0]["tag"].is_null());
    assert_eq!(f.called("DELETE", "/guilds/500/roles/r1").len(), 1);
    f.finish().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn tagged_interns_answer_under_their_own_names() {
    let mut f = Fixture::new().await;
    f.serve().await;
    // One message asks both; a replay changes nothing.
    let both = tag(
        "1001",
        "60",
        "7",
        "<@&r1> fix it, <@&r2> review",
        &["r1", "r2"],
    );
    assert!(f.discord.admit(BOT, &both).await.unwrap());
    assert!(!f.discord.admit(BOT, &both).await.unwrap());
    let jobs = f.jobs().await;
    let asked: Vec<_> = jobs.iter().map(|(_, intern)| intern.as_deref()).collect();
    assert_eq!(asked, [Some("scout"), Some("other")]);
    let scout = &jobs[0].0;
    assert!(f.step().await);
    let mut event = f.event(scout).await;
    let text = |e: &Event| {
        zuse_protocol::slack::InternRequest::parse(&e.text)
            .unwrap()
            .text
            .to_owned()
    };
    assert_eq!(text(&event), "fix it, @Builder review");
    assert_eq!(event.reply_channel.as_deref(), Some("1001"));
    event.result = Some("Fixed.".into());
    f.discord.save(BOT, &event, "finish", 0).await.unwrap();
    sqlx::query("UPDATE zuse_rust_discord_jobs SET phase='dead' WHERE zapper_id='other'")
        .execute(&f.pool)
        .await
        .unwrap();
    assert!(f.step().await);
    let posted = f.called("POST", "/webhooks/w1/hook");
    assert_eq!(posted.len(), 1);
    assert_eq!(posted[0]["content"], "Fixed.");
    assert_eq!(posted[0]["username"], "Scout");
    let avatar = posted[0]["avatar_url"].as_str().unwrap();
    assert!(avatar.starts_with("https://cloud.test/discord/avatars/"));
    assert_eq!(posted[0]["allowed_mentions"], json!({"parse":[]}));

    // An untagged reply goes to whoever spoke last, without a recap.
    let reply = message("1002", "1001", "7", "thanks, and the docs?", false);
    assert!(f.discord.admit(BOT, &reply).await.unwrap());
    assert!(f.step().await);
    assert_eq!(f.jobs().await[2].1.as_deref(), Some("scout"));
    assert_eq!(text(&f.event("1002").await), "thanks, and the docs?");
    sqlx::query("UPDATE zuse_rust_discord_jobs SET phase='dead'")
        .execute(&f.pool)
        .await
        .unwrap();

    // Builder joins and reads what was said; replies now go to Builder.
    let join = tag("1003", "1001", "7", "<@&r2> your turn", &["r2"]);
    assert!(f.discord.admit(BOT, &join).await.unwrap());
    assert!(f.step().await);
    let joined = f.jobs().await[3].0.clone();
    assert_eq!(
        text(&f.event(&joined).await),
        "your turn\n\nEarlier in this thread:\nAda: fix it\nScout: The cache was stale."
    );
    let last: String = sqlx::query_scalar("SELECT zapper_id FROM zuse_rust_discord_threads")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(last, "other");
    f.finish().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_untagged_request_asks_who_should_take_it() {
    let mut f = Fixture::new().await;
    f.serve().await;
    f.discord
        .admit(
            BOT,
            &message("1001", "60", "7", &format!("<@{BOT}> fix it"), true),
        )
        .await
        .unwrap();
    assert!(f.step().await);
    assert!(f.step().await);
    assert_eq!(f.phase("1001").await, "choose");
    assert!(!f.step().await, "it waits for a choice");
    let question = f.posted().pop().unwrap().1;
    let buttons = &question["components"][0]["components"];
    assert_eq!(
        (&buttons[0]["label"], &buttons[1]["label"]),
        (&json!("Builder"), &json!("Scout"))
    );
    let press = |user: &str| json!({"id":"i1","token":"t","member":{"user":{"id":user}},"data":{"custom_id":buttons[1]["custom_id"]}});
    f.discord.picked(BOT, &press("8")).await.unwrap();
    assert_eq!(f.phase("1001").await, "choose", "only the asker chooses");
    f.discord.picked(BOT, &press("7")).await.unwrap();
    assert_eq!(
        f.called("POST", "/interactions/i1/t/callback")[1]["type"],
        7
    );
    assert!(f.step().await);
    assert_eq!(f.phase("1001").await, "enqueue");
    assert_eq!(f.jobs().await[0].1.as_deref(), Some("scout"));

    // A direct message can name the Intern, which then keeps the conversation.
    for (id, text) in [("1002", "builder: is it up?"), ("1003", "and now?")] {
        f.discord.admit(BOT, &direct(id, "7", text)).await.unwrap();
        sqlx::query("UPDATE zuse_rust_discord_jobs SET phase='dead' WHERE event_id<>$1")
            .bind(id)
            .execute(&f.pool)
            .await
            .unwrap();
        assert!(f.step().await);
        assert_eq!(f.phase(id).await, "enqueue");
    }
    let jobs = f.jobs().await;
    assert_eq!(
        (jobs[1].1.as_deref(), jobs[2].1.as_deref()),
        (Some("other"), Some("other"))
    );
    assert!(f.event("1002").await.text.ends_with("\n\nis it up?"));

    // Someone Zuse does not know gets told how to connect, and runs nothing.
    for stranger in [
        tag("1004", "60", "8", "<@&r1> fix it", &["r1"]),
        message("1005", "60", "8", &format!("<@{BOT}> scout fix it"), true),
    ] {
        sqlx::query("UPDATE zuse_rust_discord_jobs SET phase='dead'")
            .execute(&f.pool)
            .await
            .unwrap();
        f.discord.admit(BOT, &stranger).await.unwrap();
        assert!(f.step().await);
        assert!(f.step().await);
        let said = f.posted().pop().unwrap().1;
        assert!(
            said["content"]
                .as_str()
                .unwrap()
                .contains("linked Zuse accounts")
        );
    }
    f.finish().await;
}

#[test]
fn untagged_thread_messages_to_other_people_are_ignored() {
    // Plain untagged follow-up in a thread still goes through.
    let plain = message("1", "1001", "7", "looks good, ship it", false);
    assert!(gateway::request(&plain, BOT, &[]).is_some());

    // Mentioning another person in a thread is ignored.
    let mut to_person = message("2", "1001", "7", "<@8> can you check?", false);
    to_person["mentions"] = json!([{"id":"8","username":"sam"}]);
    assert!(gateway::request(&to_person, BOT, &[]).is_none());

    // Mentioning a non-Intern role or @everyone is ignored.
    let mut to_role = message("3", "1001", "7", "<@&999> fyi", false);
    to_role["mention_roles"] = json!(["999"]);
    assert!(gateway::request(&to_role, BOT, &[]).is_none());

    let mut to_all = message("4", "1001", "7", "@everyone heads up", false);
    to_all["mention_everyone"] = json!(true);
    assert!(gateway::request(&to_all, BOT, &[]).is_none());

    // Replying to another human's message is ignored.
    let mut reply_human = message("5", "1001", "7", "agreed", false);
    reply_human["type"] = json!(19);
    reply_human["referenced_message"] = json!({"author":{"id":"8","bot":false}});
    assert!(gateway::request(&reply_human, BOT, &[]).is_none());

    // Replying to an Intern webhook message still goes through.
    let mut reply_intern = message("6", "1001", "7", "use Postgres", false);
    reply_intern["type"] = json!(19);
    reply_intern["referenced_message"] = json!({"webhook_id":"w1","author":{"id":"w1","bot":true}});
    assert!(gateway::request(&reply_intern, BOT, &[]).is_some());
}

#[tokio::test]
#[ignore = "requires explicit ZUSE_CLOUD_TEST_DATABASE_URL"]
async fn in_thread_agent_question_is_posted_and_answered_with_reactions() {
    let f = Fixture::new().await;
    for sql in [
        include_str!("../../migrations/0011_transcript_heads.sql"),
        include_str!("../../migrations/0016_task_history.sql"),
        crate::runtime::allocation::MIGRATION,
        include_str!("../../tests/fixtures/creation.sql"),
        include_str!("../../migrations/0009_computers.sql"),
        include_str!("../../migrations/0008_launch_assets.sql"),
        include_str!("../../migrations/0015_github.sql"),
        include_str!("../../migrations/0017_account_events.sql"),
        crate::runtime::task_commands::MIGRATION,
        crate::runtime::messages::MIGRATION,
    ] {
        sqlx::raw_sql(sql).execute(&f.pool).await.unwrap();
    }
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=$1 WHERE workspace_id='ws-bob'")
        .bind(
            json!({"agent":"claude-code","commandDeliveryMode":"server-admitted-v2",
            "rustCommandAdmissionVersion":2,"rustCommandMailboxEnabled":true,
            "rustSessionCommandVersion":1,
            "runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC}),
        )
        .execute(&f.pool)
        .await
        .unwrap();
    let at = now();
    sqlx::query("INSERT INTO api_cloud_billing_periods(period_id,account_id,status,currency,period_start,period_end,included_provider_cost_micros,markup_basis_points,overage_cap_micros) VALUES('period','user-bob','active','USD',$1,$2,1000000000,0,1000000000)")
        .bind(at - 1000).bind(at + 86_400_000).execute(&f.pool).await.unwrap();
    let policy = json!({
        "agent": "claude-code",
        "runtimeMode": zuse_protocol::cloud::CloudRuntimeMode::Auto,
        "initialModel": "claude-sonnet-4-6",
        "reasoning": null,
        "modelOptions": {},
        "catalog": zuse_protocol::cloud_catalog::CloudAgentModels {
            id: zuse_protocol::HarnessId::ClaudeCode,
            name: "Claude Code".into(),
            default_model: "claude-sonnet-4-6".into(),
            // A computer offers the model it was launched with.
            models: vec![serde_json::from_value(
                json!({"id":"claude-sonnet-4-6","label":"Claude Sonnet 4.6"}),
            )
            .unwrap()],
        },
    });
    let sealed_policy = f
        .discord
        .master
        .seal_api(
            "task-command-v2:user-bob:ws-bob::policy:1",
            &policy.to_string(),
        )
        .unwrap();
    sqlx::raw_sql("INSERT INTO zuse_rust_control_owners VALUES('workspace','ws-bob','rust',1,1) ON CONFLICT DO NOTHING")
        .execute(&f.pool).await.unwrap();
    sqlx::query("INSERT INTO zuse_rust_task_command_policies(workspace_id,owner_id,policy_revision,ciphertext,created_at,updated_at) VALUES('ws-bob','user-bob',1,$1,1,1)")
        .bind(sealed_policy)
        .execute(&f.pool)
        .await
        .unwrap();
    sqlx::raw_sql("INSERT INTO zuse_rust_task_command_sessions(workspace_id,session_id,thread_id,state,created_at) VALUES('ws-bob','coordinator','chat-bob','active',1)")
        .execute(&f.pool).await.unwrap();
    f.connect().await;
    f.link().await;
    // Start a request in a DM; it gets 👀 and moves to poll.
    f.discord
        .admit(BOT, &direct("2001", "7", "set up the database"))
        .await
        .unwrap();
    assert!(f.step().await);
    assert!(f.step().await);
    assert_eq!(f.phase("2001").await, "poll");
    assert!(
        f.calls
            .lock()
            .unwrap()
            .iter()
            .any(|(m, p, _)| m == "PUT" && p.contains("/messages/2001/reactions/%F0%9F%91%80/@me")),
        "received message gets 👀"
    );
    let typing = |f: &Fixture| {
        f.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p, _)| m == "POST" && p == "/channels/70/typing")
            .count()
    };
    assert_eq!(typing(&f), 1, "the bot types once the request is queued");
    // Each poll renews it while the Intern works.
    let mut working = f.event("2001").await;
    working.typed_at = 0;
    f.discord.save(BOT, &working, "poll", 0).await.unwrap();
    assert!(f.step().await);
    assert_eq!(f.phase("2001").await, "poll");
    assert_eq!(typing(&f), 2, "a poll while working renews the typing");

    // Publish a projection where the agent asked a question mid-turn.
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
    let mut f = f;
    let access = crate::access::Access {
        actor: Principal {
            account_id: "user-bob".into(),
        },
        scope: crate::access::Scope::Personal,
        owner_id: "user-bob".into(),
        membership: None,
    };
    let data = f
        .discord
        .app
        .runtime
        .as_ref()
        .unwrap()
        .command_data_key("ws-bob", &access)
        .await
        .unwrap();
    let encoded_key = data["encodedKey"].as_str().unwrap().to_owned();
    let msg_id = format!("{}-message", command_id(BOT, "2001"));
    let cursor = zuse_cloud_projection::Cursor {
        epoch: "e1".into(),
        version: 1,
    };
    let head_json = json!({
        "schemaVersion": 1,
        "payloadFormat": zuse_cloud_projection::FORMAT,
        "workspaceId": "ws-bob",
        "sessionId": "coordinator",
        "runtimeGeneration": 1,
        "cursor": cursor,
        "chat": {"id": "coordinator", "deviceId": "runtime", "archived": false, "createdAt": "2026-10-29T00:00:00Z"},
        "conversations": [],
        "transcript": {"reset": [
            {"id": msg_id, "role": "user", "parts": [], "createdAt": 1, "deviceId": "runtime"},
            {"id": "a1", "role": "assistant", "createdAt": 2, "deviceId": "runtime", "parts": [{
                "kind": "input",
                "id": "in-req-1",
                "requestId": "req-1",
                "resolved": false,
                "questions": [{
                    "id": "db",
                    "header": "",
                    "question": "Which database?",
                    "options": ["Postgres", "SQLite"]
                }]
            }]}
        ]},
        "queue": [],
        "queuePaused": false,
        "olderMessageSequence": null
    });
    let head: zuse_cloud_projection::Head = serde_json::from_value(head_json).unwrap();
    let key = zuse_cloud_projection::TranscriptKey::parse(&encoded_key).unwrap();
    let upload = key
        .seal("ws-bob", "coordinator", &cursor, None, &head)
        .unwrap();
    let object = crate::transcript::formatted_key("ws-bob", "coordinator", 1, &cursor, None, true);
    sqlx::query("INSERT INTO api_cloud_transcript_checkpoints VALUES('ws-bob','coordinator',1,$1,1,$2,$3,$4,$5)")
        .bind(&cursor.epoch)
        .bind(&object)
        .bind(&upload.ciphertext_sha256)
        .bind(upload.ciphertext.len() as i64)
        .bind(now())
        .execute(&f.pool)
        .await
        .unwrap();
    f.discord.app.store = f.discord.app.store.clone().with_transcripts(
        Arc::new(OneObject {
            key: object,
            bytes: upload.ciphertext.into_bytes(),
        }),
        MasterKey::parse(&B64.encode([27; 32])).unwrap(),
    );

    // Poll posts the question once (a second poll does not repeat it).
    assert!(f.step().await);
    assert_eq!(f.phase("2001").await, "poll");
    assert_eq!(f.posted().len(), 1);
    let asked_text = f.posted()[0].1["content"].as_str().unwrap().to_owned();
    assert!(asked_text.contains("Which database?"), "{asked_text}");
    assert!(asked_text.contains("2. SQLite"), "{asked_text}");
    // Long after the last renewal, a waiting question still stops the typing.
    let mut waiting = f.event("2001").await;
    waiting.typed_at = 0;
    f.discord.save(BOT, &waiting, "poll", 0).await.unwrap();
    assert!(f.step().await);
    assert_eq!(f.posted().len(), 1, "question is only posted once");
    assert_eq!(
        typing(&f),
        2,
        "no typing while a question waits on a person"
    );

    // Replying "2" in the same DM answers the pending question via RespondInput.
    f.discord
        .admit(BOT, &direct("2002", "7", "2"))
        .await
        .unwrap();
    // Pause 2001 momentarily so 2002 runs next.
    sqlx::query("UPDATE zuse_rust_discord_jobs SET next_at=$1 WHERE event_id='2001'")
        .bind(now() + 600_000)
        .execute(&f.pool)
        .await
        .unwrap();
    assert!(f.discord.work_once().await.unwrap());
    assert_eq!(f.phase("2002").await, "enqueue");
    assert!(f.discord.work_once().await.unwrap());
    assert_eq!(
        f.phase("2002").await,
        "done",
        "{:?}",
        f.event("2002").await.result
    );
    assert!(
        f.calls
            .lock()
            .unwrap()
            .iter()
            .any(|(m, p, _)| m == "PUT" && p.contains("/messages/2002/reactions/%E2%9C%85/@me")),
        "answered reply gets ✅"
    );
    // Verify the decrypted RespondInput command in the mailbox carries ["SQLite"] for req-1.
    let envelope: Value = sqlx::query_scalar(
        "SELECT envelope FROM zuse_rust_mailbox_commands WHERE workspace_id='ws-bob' AND command_id=$1",
    )
    .bind(command_id(BOT, "2002"))
    .fetch_one(&f.pool)
    .await
    .unwrap();
    let envelope: zuse_protocol::cloud_commands::CommandEnvelope =
        serde_json::from_value(envelope).unwrap();
    let cmd_key = zuse_cloud_runtime::mailbox::CommandKey::parse(&encoded_key).unwrap();
    let command: Value = serde_json::from_slice(&cmd_key.decrypt(&envelope).unwrap()).unwrap();
    assert_eq!(command["payload"]["kind"], "respondInput");
    assert_eq!(command["payload"]["requestId"], "req-1");
    assert_eq!(
        command["payload"]["answers"],
        json!([{"questionId": "db", "labels": ["SQLite"]}])
    );

    f.finish().await;
}
