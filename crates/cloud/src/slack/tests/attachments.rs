//! Files people attach in Slack, and requests from teammates who never
//! linked a Zuse account (SLACK-29, SLACK-30).
use super::*;
use crate::slack::attachments::{self, Copier, Missing};
use crate::slack::worker::RunsAs;
use axum::http::HeaderMap;
use std::collections::BTreeMap;
use std::sync::Mutex;

const TOKEN: &str = "fixture-worker-token-of-at-least-32-bytes";

/// Object storage that knows how large each stored part is.
#[derive(Default)]
struct Shelf(Mutex<BTreeMap<String, u64>>);
#[async_trait::async_trait]
impl crate::objects::Objects for Shelf {
    async fn get(&self, _key: &str) -> Result<Option<Vec<u8>>, ApiError> {
        Ok(None)
    }
    async fn put(&self, _key: &str, _bytes: &[u8]) -> Result<(), ApiError> {
        panic!("a file's bytes reached the server")
    }
    fn presign(
        &self,
        _request: crate::objects::Presign,
        key: &str,
        _now_ms: i64,
    ) -> Result<String, ApiError> {
        Ok(format!("https://fixture.r2.cloudflarestorage.com/{key}"))
    }
    async fn size(&self, key: &str) -> Result<Option<u64>, ApiError> {
        Ok(self.0.lock().unwrap().get(key).copied())
    }
}

type Copies = Arc<Mutex<Vec<Value>>>;
/// The fixture with our Worker and object storage beside it. The Worker
/// refuses files with `broken` in their address.
async fn with_worker(mut slack: Slack) -> (Slack, Copies) {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
    let shelf = Arc::new(Shelf::default());
    let copies = Copies::default();
    let (stored, seen) = (shelf.clone(), copies.clone());
    let worker = Router::new().route(
        "/copy",
        post(
            move |headers: HeaderMap, axum::Json(body): axum::Json<Value>| {
                let (stored, seen) = (stored.clone(), seen.clone());
                async move {
                    assert_eq!(headers["authorization"], format!("Bearer {TOKEN}"));
                    assert_eq!(body["source"]["token"], "xoxb-test-only");
                    let size = body["sizeBytes"].as_u64().unwrap() as usize;
                    let broken = body["source"]["url"].as_str().unwrap().contains("broken");
                    for part in body["asset"]["parts"].as_array().into_iter().flatten() {
                        let seq = part["seq"].as_u64().unwrap() as usize;
                        let key = part["url"]
                            .as_str()
                            .unwrap()
                            .strip_prefix("https://fixture.r2.cloudflarestorage.com/")
                            .unwrap();
                        stored.0.lock().unwrap().insert(
                            key.to_owned(),
                            (zuse_protocol::cloud_assets::part_len(size, seq) + 16) as u64,
                        );
                    }
                    seen.lock().unwrap().push(body);
                    if broken {
                        return (
                            StatusCode::BAD_GATEWAY,
                            axum::Json(json!({"error":"source"})),
                        );
                    }
                    (
                        StatusCode::OK,
                        axum::Json(json!({"sha256":B64.encode([5;32]),"sizeBytes":size})),
                    )
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(listener, worker).await.unwrap();
    });
    let key = B64.encode([27; 32]);
    let signing = ed25519_dalek::SigningKey::from_bytes(&[26; 32]);
    let jwk = json!({"kty":"OKP","crv":"Ed25519","d":B64.encode([26;32]),"x":B64.encode(signing.verifying_key().as_bytes())});
    slack.app.runtime = Some(Arc::new(
        crate::runtime::RuntimeControl::from_pool(
            slack.pool.clone(),
            MasterKey::parse(&key).unwrap(),
            crate::tickets::TicketSigner::from_jwk(&jwk.to_string(), "https://api-rust.zuse.sh")
                .unwrap(),
        )
        .with_creation_accounts(vec!["user-bob".into()])
        .with_transcript_objects(shelf),
    ));
    slack.config = Arc::new(Config {
        signing_secret: "signing-fixture".into(),
        client_id: "client".into(),
        client_secret: "secret".into(),
        redirect_uri: "https://api-rust.zuse.sh/slack/oauth/callback".into(),
        copier: Some(Copier::new(&origin, TOKEN.into())),
    });
    (slack, copies)
}
fn file(id: &str, name: &str, size: usize) -> Value {
    json!({"id":id,"name":name,"size":size,"url_private_download":format!("https://files.slack.com/files-pri/T-{id}/download/{name}")})
}
fn mention_with(files: Value) -> Value {
    let mut mention: Value = serde_json::from_str(MENTION).unwrap();
    mention["event"]["files"] = files;
    mention
}
/// The one message the chat was sent, as its computer reads it.
async fn sent(slack: &Slack) -> Value {
    let command = accepted(&slack.pool).await[0].0.clone();
    sent_as(slack, &command).await
}
async fn sent_as(slack: &Slack, command: &str) -> Value {
    let sealed: String =
        sqlx::query_scalar("SELECT ciphertext FROM zuse_rust_task_command_queue WHERE queue_id=$1")
            .bind(command)
            .fetch_one(&slack.pool)
            .await
            .unwrap();
    let context = format!(
        "task-command-v2:user-bob:{}:{}:queue:{command}",
        CHAT.0, CHAT.1
    );
    serde_json::from_slice(&slack.master.open_api(&context, &sealed).unwrap()).unwrap()
}
async fn asset_tables(slack: &Slack) {
    for sql in [
        crate::runtime::assets::RELEASE_MIGRATION,
        include_str!("../../../migrations/0063_direct_attachment_uploads.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&slack.pool).await.unwrap();
    }
}

#[test]
fn a_files_name_size_and_place_decide_whether_it_comes_along() {
    let mb = 1024 * 1024;
    let files = attachments::attached(&json!({"files":[
        file("F1", "crash report.mov", 5 * mb),
        file("F2", "a/b\u{7}.png", 10),
        file("F3", "huge.mov", 34 * mb),
        {"id":"F4","name":"plan","size":10,"is_external":true,"url_private":"https://docs.example.com/plan"},
        {"id":"F5","mode":"tombstone"},
        {"id":"F6","size":10,"url_private":"https://files.slack.com/x"},
    ]}));
    let read: Vec<_> = files.iter().map(|f| (f.name.as_str(), f.missing)).collect();
    assert_eq!(
        read,
        [
            ("crash report.mov", None),
            ("b.png", None),
            ("huge.mov", Some(Missing::TooLarge)),
            ("plan", Some(Missing::Unreadable)),
            ("F6", None),
        ]
    );
    let note = attachments::left_behind(&files);
    assert!(note.contains("huge.mov (34 MB, and files from Slack can be up to 20 MB)"));
    assert!(note.contains("plan (it could not be read from Slack)"));
    assert!(!note.contains("crash report.mov"));
    assert_eq!(attachments::left_behind(&files[..2]), "");
    assert_eq!(
        attachments::named(&files[..2]),
        " [attached: crash report.mov, b.png]"
    );

    // The same file in two messages is one, and one request has a limit.
    let mut all = files[..1].to_vec();
    attachments::add(&mut all, files[..1].to_vec());
    assert_eq!(all.len(), 1);
    let more: Vec<Value> = (0..25)
        .map(|n| file(&format!("N{n}"), "n.txt", 1))
        .collect();
    attachments::add(&mut all, attachments::attached(&json!({"files":more})));
    assert_eq!(all.iter().filter(|f| f.missing.is_none()).count(), 20);
    assert_eq!(all.last().unwrap().missing, Some(Missing::TooMany));
    let long = format!("{}.png", "é".repeat(300));
    let named = attachments::attached(&json!({"files":[file("F7", &long, 1)]}));
    assert!(named[0].name.len() <= 200 && named[0].name.ends_with(".png"));
}

/// SLACK-29: a computer whose runtime takes fewer files gets as many as it
/// takes, and a note about the rest that would not fit is left out.
#[test]
fn what_a_computer_takes_never_refuses_the_request() {
    let mb = 1024 * 1024;
    let read = |sizes: &[usize], most: usize| -> Vec<bool> {
        let files: Vec<Value> = (0..)
            .zip(sizes)
            .map(|(n, size)| file(&format!("N{n}"), "n.txt", *size))
            .collect();
        let mut files = attachments::attached(&json!({"files":files}));
        attachments::limit(&mut files, most);
        files.iter().map(|file| file.missing.is_none()).collect()
    };
    assert_eq!(read(&[1; 10], 20), [true; 10]);
    assert_eq!(read(&[1; 10], 8)[7..], [true, false, false]);
    assert_eq!(read(&[15 * mb, 15 * mb, 4 * mb], 20), [true; 3]);
    assert_eq!(read(&[15 * mb, 15 * mb, 4 * mb], 8), [true, false, true]);

    let lost = attachments::attached(&json!({"files":[{"id":"F1","name":"plan","size":10}]}));
    let most = zuse_protocol::cloud_task_commands::MAX_TEXT_BYTES;
    let long = "x".repeat(most - 10);
    assert_eq!(attachments::with_left_behind(&long, &lost), long);
    assert!(attachments::with_left_behind("fix this", &lost).contains("plan (it could not"));
}

/// The Worker (`infra/cloud/attachments`) seals parts as the apps do. Its own
/// test asserts these same bytes.
#[test]
fn our_worker_seals_a_part_as_a_computer_opens_it() {
    let sealed =
        zuse_protocol::cloud_assets::cipher::seal(&[9; 32], "asset_a", 1, 600_000, b"hello");
    let hex: String = sealed.iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(hex, "10ec950024c4aa49a15f74b681cd8131650c38a617");
}

/// SLACK-29: a file attached to a request reaches the chat as an attachment,
/// copied by our Worker; one that can't is named and nothing is refused.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn files_attached_in_slack_reach_the_chat_and_never_hold_it_back() {
    let (admin, pool, schema, slack, calls) = fixture().await;
    link(&slack).await;
    launched_chat(&slack).await;
    asset_tables(&slack).await;
    let (slack, copies) = with_worker(slack).await;
    let large = 34 * 1024 * 1024;
    let size = zuse_protocol::cloud_assets::PART_BYTES + 7;
    ingress(
        &slack,
        &mention_with(json!([
            file("F_SHOT", "shot.png", size),
            file("F_LONG", "long.mov", large),
            file("F_GONE", "broken.txt", 9)
        ]))
        .to_string(),
    )
    .await;
    for _ in 0..8 {
        step(&slack, "Ev_MENTION").await;
        if !accepted(&pool).await.is_empty() {
            break;
        }
    }
    let input = sent(&slack).await;
    let attached = input["attachments"].as_array().unwrap();
    assert_eq!(attached.len(), 1, "{:?}", slack_posts(&calls));
    assert_eq!(attached[0]["originalName"], "shot.png");
    assert_eq!(attached[0]["mimeType"], "image/png");
    assert_eq!(attached[0]["sizeBytes"], size);
    let text = input["text"].as_str().unwrap();
    assert!(text.contains("long.mov (34 MB"), "{text}");
    assert!(
        text.contains("broken.txt (it could not be read from Slack)"),
        "{text}"
    );
    let state: String =
        sqlx::query_scalar("SELECT state FROM zuse_rust_launch_assets WHERE asset_id=$1")
            .bind(attached[0]["assetId"].as_str().unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(state, "ready");
    // The one given up on leaves no open upload behind.
    let open: i64 =
        sqlx::query_scalar("SELECT count(*) FROM zuse_rust_launch_assets WHERE state='uploading'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(open, 0);
    // The good file once, in two parts; the large one never.
    let copies = copies.lock().unwrap().clone();
    let of = |name: &str| {
        copies
            .iter()
            .filter(|c| c["source"]["url"].as_str().unwrap().ends_with(name))
            .count()
    };
    assert_eq!(
        (of("shot.png"), of("long.mov"), of("broken.txt")),
        (1, 0, 4)
    );
    // Files are copied side by side, so they arrive in any order.
    let shot = copies
        .iter()
        .find(|c| c["source"]["url"].as_str().unwrap().ends_with("shot.png"))
        .unwrap();
    assert_eq!(shot["asset"]["parts"].as_array().unwrap().len(), 2);
    drop(slack);
    finish(admin, pool, schema).await;
}

/// SLACK-29, as reported on 2026-12-30: the thread's first message holds a
/// screen recording and someone writes "@Zuse fix this" under it.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_thread_that_already_holds_files_starts_a_task_with_them() {
    let (admin, pool, schema, slack, calls) = fixture().await;
    link(&slack).await;
    let (slack, copies) = with_worker(slack).await;
    let mut mention: Value = serde_json::from_str(THREAD).unwrap();
    mention["event"]["text"] = json!("<@U_ZUSE> fix this");
    ingress(&slack, &mention.to_string()).await;
    for _ in 0..2 {
        step(&slack, "Ev_FOLLOWUP").await;
    }
    let (phase, event) = job_event(&slack, "Ev_FOLLOWUP").await;
    assert_eq!(phase, "dispatch", "{:?}", slack_posts(&calls));
    assert_eq!(event.files.len(), 1);
    assert!(
        event
            .context
            .iter()
            .any(|line| line.ends_with("plain words for Zuse [attached: crash.mov]")),
        "{:?}",
        event.context
    );
    // Read once before the chat exists, so the chat can declare it.
    step(&slack, "Ev_FOLLOWUP").await;
    let (phase, event) = job_event(&slack, "Ev_FOLLOWUP").await;
    assert_eq!(phase, "dispatch");
    let pending = attachments::pending(&event);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].original_name, "crash.mov");
    assert_eq!(pending[0].size_bytes, 2048);
    assert!(pending[0].upload_id.len() <= 64);
    assert!(copies.lock().unwrap()[0].get("asset").is_none());
    drop(slack);
    finish(admin, pool, schema).await;
}

/// SLACK-29: a new chat's first message declares its files and waits for
/// them. When one then can't be stored, the message is taken back and the
/// request sent again without it, instead of the chat waiting 15 minutes and
/// its computer failing the turn.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_new_chat_goes_on_without_a_declared_file_that_was_lost() {
    use crate::runtime::messages::{NewMessage, Origin};
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
    use zuse_protocol::cloud_task_commands as wire;
    let (admin, pool, schema, slack, _calls) = fixture().await;
    link(&slack).await;
    launched_chat(&slack).await;
    asset_tables(&slack).await;
    let (slack, _copies) = with_worker(slack).await;
    ingress(
        &slack,
        &mention_with(json!([
            file("F_SHOT", "shot.png", 9),
            file("F_GONE", "broken.txt", 9)
        ]))
        .to_string(),
    )
    .await;
    // As the launch leaves it: both files read once, the chat created.
    let (_, mut event) = job_event(&slack, "Ev_MENTION").await;
    for file in &mut event.files {
        file.sha256 = Some(B64.encode([5; 32]));
    }
    let first = crate::runtime::launch_turn_id("ws-bob");
    event.workspace = Some("ws-bob".into());
    event.session = Some("session-bob".into());
    event.source = Some(zuse_protocol::slack::MessageSource::Slack {
        text: event.text.clone(),
        author: None,
        channel: None,
    });
    event.result_command = Some(crate::runtime::launch_command_id("ws-bob"));
    event.result_message = Some(first.clone());
    slack.save(&event, "enqueue", 0).await.unwrap();
    slack
        .app
        .runtime
        .as_ref()
        .unwrap()
        .accept_message(
            "ws-bob",
            &bob(),
            NewMessage {
                session: "session-bob".into(),
                command: crate::runtime::launch_command_id("ws-bob"),
                id: first.clone(),
                input: wire::Input::text("the first message".into()),
                origin: Origin::Chat,
            },
            now(),
        )
        .await
        .unwrap();
    for _ in 0..8 {
        step(&slack, "Ev_MENTION").await;
        if job_event(&slack, "Ev_MENTION").await.0 == "poll" {
            break;
        }
    }
    let (phase, event) = job_event(&slack, "Ev_MENTION").await;
    assert_eq!(phase, "poll");
    let command = crate::slack::worker::request_command(&event);
    assert_eq!(event.result_message, Some(format!("{command}-message")));
    assert_eq!(event.result_command, Some(command.clone()));
    let state: String =
        sqlx::query_scalar("SELECT state FROM zuse_rust_task_command_queue WHERE message_id=$1")
            .bind(&first)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_ne!(state, "queued", "the message that waited is taken back");
    let input = sent_as(&slack, &command).await;
    let attached = input["attachments"].as_array().unwrap();
    assert_eq!(attached.len(), 1);
    assert_eq!(attached[0]["originalName"], "shot.png");
    let text = input["text"].as_str().unwrap();
    assert!(
        text.contains("broken.txt (it could not be read from Slack)"),
        "{text}"
    );
    drop(slack);
    finish(admin, pool, schema).await;
}

/// SLACK-29: nobody copies the files a refused request declared, so the
/// thread's next request starts a chat of its own. One that exists stays.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_refused_start_is_forgotten_unless_its_chat_exists() {
    let (admin, pool, schema, slack, _calls) = fixture().await;
    let event = http::event(&serde_json::from_str(MENTION).unwrap(), "U_ZUSE").unwrap();
    sqlx::query("INSERT INTO zuse_rust_slack_threads(team_id,channel_id,thread_ts,account_id,actor_id,creation_request) VALUES($1,$2,$3,'user-bob','user-bob','sealed')")
        .bind(&event.team).bind(&event.channel).bind(&event.thread)
        .execute(&pool).await.unwrap();
    sqlx::query(
        "UPDATE api_cloud_workspaces SET idempotency_key='made' WHERE workspace_id='ws-bob'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let threads = async || -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM zuse_rust_slack_threads")
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    slack
        .forget_launch(&event, "user-bob", "made")
        .await
        .unwrap();
    assert_eq!(threads().await, 1);
    slack
        .forget_launch(&event, "user-bob", "refused")
        .await
        .unwrap();
    assert_eq!(threads().await, 0);
    drop(slack);
    finish(admin, pool, schema).await;
}

/// SLACK-30: in a Slack workspace connected to a team, anyone in it can ask
/// Zuse. A thread stays with the account it was started on; a new one runs
/// as the sender when they are linked, otherwise as whoever connected Slack.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_teammate_without_a_linked_account_asks_as_whoever_connected_slack() {
    let (admin, pool, schema, slack, _calls) = fixture().await;
    link(&slack).await;
    let team = Some("organization:org-team");
    sqlx::raw_sql(
        "UPDATE zuse_rust_slack_installs SET scope_owner='organization:org-team';
         UPDATE zuse_rust_slack_members SET account_id='organization:org-team',organization_id='org-team'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let ask = async |user: &str, thread: &str, scope: Option<&str>, installer: Option<&str>| {
        let mut body = mention_from(user, "Ev_ASK", "1793296999.000100");
        body["event"]["thread_ts"] = json!(thread);
        let mut event = http::event(&body, "U_ZUSE").unwrap();
        let own = slack.member("T_WORKSPACE", user).await.unwrap();
        match slack
            .runs_as(
                &mut event,
                "xoxb-test-only",
                "U_ZUSE",
                scope,
                installer,
                own,
            )
            .await
            .unwrap()
        {
            RunsAs::Own(member) => format!("own {}", member.actor_id),
            RunsAs::Teammate(member) => format!("for {}", member.actor_id),
            RunsAs::Nobody => "nobody".into(),
            RunsAs::Outsider => "outsider".into(),
            RunsAs::Ignored => "ignored".into(),
        }
    };
    // One linked member: teammates ask as them, guests, partners and bots don't.
    assert_eq!(ask("U_ADA", "1", team, None).await, "own user-bob");
    assert_eq!(ask("U_DIOGO", "1", team, None).await, "for user-bob");
    assert_eq!(ask("U_GUEST", "1", team, None).await, "outsider");
    assert_eq!(ask("U_EXTERNAL", "1", team, None).await, "outsider");
    assert_eq!(ask("U_ROBOT", "1", team, None).await, "ignored");
    // A personal account's Slack is its owner's alone.
    assert_eq!(ask("U_DIOGO", "1", Some("user-bob"), None).await, "nobody");

    // Two linked: whoever connected Slack, and nobody when that isn't known.
    sqlx::query("INSERT INTO zuse_rust_slack_members SELECT team_id,'U_EVE',account_id,'user-alice',organization_id,settings,'other' FROM zuse_rust_slack_members")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(ask("U_DIOGO", "1", team, None).await, "nobody");
    assert_eq!(
        ask("U_DIOGO", "1", team, Some("U_EVE")).await,
        "for user-alice"
    );
    // Whoever writes in it, a thread runs on the account it was started on.
    sqlx::query("INSERT INTO zuse_rust_slack_threads(team_id,channel_id,thread_ts,account_id,actor_id,workspace_id,session_id) VALUES('T_WORKSPACE','C_TASKS','2','organization:org-team','user-bob','ws-bob','session-bob')")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        ask("U_DIOGO", "2", team, Some("U_EVE")).await,
        "for user-bob"
    );
    assert_eq!(ask("U_EVE", "2", team, Some("U_EVE")).await, "for user-bob");
    assert_eq!(
        ask("U_EVE", "3", team, Some("U_EVE")).await,
        "own user-alice"
    );
    assert_eq!(ask("U_ADA", "2", team, Some("U_EVE")).await, "own user-bob");
    drop(slack);
    finish(admin, pool, schema).await;
}

/// SLACK-30: the teammate who started a thread continues it with plain
/// replies; the member whose account it runs on doesn't by talking in it.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn plain_replies_continue_a_thread_for_the_teammate_who_started_it() {
    let (admin, pool, schema, slack, _calls) = fixture().await;
    link(&slack).await;
    launched_chat(&slack).await;
    let mut mention: Value = serde_json::from_str(MENTION).unwrap();
    mention["event"]["user"] = json!("U_DIOGO");
    ingress(&slack, &mention.to_string()).await;
    assert_eq!(jobs(&slack).await, 1);
    let (_, mut launch) = job_event(&slack, "Ev_MENTION").await;
    launch.result_command = Some(crate::runtime::launch_command_id("ws-bob"));
    slack.save(&launch, "poll", 0).await.unwrap();
    ingress(
        &slack,
        &task_reply("U_ADA", "nice one", "1793296901.000001", "Ev_SIDE"),
    )
    .await;
    assert_eq!(jobs(&slack).await, 1);
    ingress(
        &slack,
        &task_reply("U_DIOGO", "and the docs", "1793296902.000001", "Ev_MORE"),
    )
    .await;
    assert_eq!(jobs(&slack).await, 2);
    // Once the request that launched it is forgotten, a later one in the
    // thread doesn't make its sender the one who started it.
    sqlx::query("DELETE FROM zuse_rust_slack_jobs WHERE event_id='Ev_MENTION'")
        .execute(&pool)
        .await
        .unwrap();
    ingress(
        &slack,
        &task_reply("U_DIOGO", "hm", "1793296903.000001", "Ev_LATE"),
    )
    .await;
    assert_eq!(jobs(&slack).await, 1);
    drop(slack);
    finish(admin, pool, schema).await;
}
