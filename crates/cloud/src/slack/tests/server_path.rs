//! Slack requests go the one way every message goes, and the server alone
//! runs a lost turn again.
use super::*;

/// The chat a Slack request launched: its computer takes its messages through
/// the server, and the [`MENTION`]'s thread is bound to it.
pub(super) const CHAT: (&str, &str) = ("ws-bob", "session-bob");
pub(super) async fn launched_chat(slack: &Slack) {
    task_tables(slack).await;
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=$1 WHERE workspace_id='ws-bob'")
        .bind(
            json!({"agent":"claude-code","commandDeliveryMode":"server-admitted-v2",
            "rustCommandAdmissionVersion":2,"rustCommandMailboxEnabled":true,
            "rustSessionCommandVersion":1,
            "runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC}),
        )
        .execute(&slack.pool)
        .await
        .unwrap();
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
    let sealed = slack
        .master
        .seal_api(
            "task-command-v2:user-bob:ws-bob::policy:1",
            &policy.to_string(),
        )
        .unwrap();
    sqlx::raw_sql("INSERT INTO zuse_rust_control_owners VALUES('workspace','ws-bob','rust',1,1) ON CONFLICT DO NOTHING")
        .execute(&slack.pool).await.unwrap();
    sqlx::query("INSERT INTO zuse_rust_task_command_policies(workspace_id,owner_id,policy_revision,ciphertext,created_at,updated_at) VALUES('ws-bob','user-bob',1,$1,1,1)")
        .bind(sealed)
        .execute(&slack.pool)
        .await
        .unwrap();
    sqlx::raw_sql("INSERT INTO zuse_rust_task_command_sessions(workspace_id,session_id,thread_id,state,created_at) VALUES('ws-bob','session-bob','chat-bob','active',1)")
        .execute(&slack.pool).await.unwrap();
    thread(slack).await;
}
/// The [`MENTION`]'s thread belongs to the chat.
async fn thread(slack: &Slack) {
    sqlx::raw_sql("INSERT INTO zuse_rust_slack_threads(team_id,channel_id,thread_ts,account_id,actor_id,workspace_id,session_id) VALUES('T_WORKSPACE','C_ENGINEERING','1793296800.000100','user-bob','user-bob','ws-bob','session-bob')")
        .execute(&slack.pool).await.unwrap();
}
/// The tables the server keeps messages in.
async fn task_tables(slack: &Slack) {
    for sql in [
        include_str!("../../../tests/fixtures/transcript.sql"),
        include_str!("../../../migrations/0011_transcript_heads.sql"),
        include_str!("../../../migrations/0016_task_history.sql"),
        include_str!("../../../migrations/0009_computers.sql"),
        include_str!("../../../migrations/0008_launch_assets.sql"),
        include_str!("../../../migrations/0015_github.sql"),
        include_str!("../../../migrations/0017_account_events.sql"),
        crate::runtime::task_commands::MIGRATION,
        crate::runtime::messages::MIGRATION,
    ] {
        sqlx::raw_sql(sql).execute(&slack.pool).await.unwrap();
    }
}
/// The messages the server keeps for the chat, in the order they came.
pub(super) async fn accepted(pool: &PgPool) -> Vec<(String, String, Option<String>)> {
    sqlx::query_as("SELECT queue_id,message_id,origin FROM zuse_rust_task_command_queue WHERE workspace_id='ws-bob' ORDER BY position,queue_id")
        .fetch_all(pool)
        .await
        .unwrap()
}
pub(super) fn bob() -> Access {
    Access {
        actor: Principal {
            account_id: "user-bob".into(),
        },
        scope: crate::access::Scope::Personal,
        owner_id: "user-bob".into(),
        membership: None,
    }
}

fn posts(calls: &std::sync::Mutex<Vec<(String, Value)>>) -> Vec<String> {
    calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(method, _)| method == "chat.postMessage")
        .map(|(_, body)| body["text"].as_str().unwrap_or_default().to_owned())
        .collect()
}
async fn phase(pool: &PgPool, event: &str) -> String {
    sqlx::query_scalar("SELECT phase FROM zuse_rust_slack_jobs WHERE event_id=$1")
        .bind(event)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// SLACK-27: a thread whose computer is from before the server took messages
/// gets the answer every sender gets there, in words. Nothing goes round the
/// server into the computer's mailbox.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_thread_on_a_computer_from_before_server_messages_is_told_so() {
    let (admin, pool, schema, slack, calls) = fixture().await;
    link(&slack).await;
    task_tables(&slack).await;
    thread(&slack).await;
    sqlx::raw_sql("INSERT INTO zuse_rust_control_owners VALUES('workspace','ws-bob','rust',1,1) ON CONFLICT DO NOTHING")
        .execute(&pool).await.unwrap();
    // A computer that takes commands in its mailbox only.
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=$1 WHERE workspace_id='ws-bob'")
        .bind(json!({"agent":"claude-code","rustCommandMailboxEnabled":true,"runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC}))
        .execute(&pool)
        .await
        .unwrap();
    ingress(&slack, MENTION).await;
    for _ in 0..2 {
        step(&slack, "Ev_MENTION").await;
    }
    // The refusal ends the step, and is what the thread is told next.
    sqlx::query("UPDATE zuse_rust_slack_jobs SET next_at=0 WHERE event_id='Ev_MENTION'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        slack.work_once().await.unwrap_err().code,
        "server_command_admission_update_required"
    );
    step(&slack, "Ev_MENTION").await;
    assert_eq!(phase(&pool, "Ev_MENTION").await, "done");
    let kept: i64 = sqlx::query_scalar("SELECT (SELECT COUNT(*) FROM zuse_rust_mailbox_commands)+(SELECT COUNT(*) FROM zuse_rust_task_command_queue)")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(kept, 0);
    assert_eq!(
        posts(&calls),
        [super::worker::refusal_text(
            "server_command_admission_update_required"
        )]
    );
    assert!(posts(&calls)[0].contains("Start a new thread"));
    drop(slack);
    finish(admin, pool, schema).await;
}

/// SLACK-24: Slack never sends a request again. While the server runs a lost
/// turn again the request is on its way; a turn the server left interrupted
/// is told once, in words.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn slack_waits_for_the_servers_retry_and_never_sends_again() {
    let (admin, pool, schema, mut slack, calls) = fixture().await;
    link(&slack).await;
    launched_chat(&slack).await;
    // Its computer has published nothing yet.
    slack.app.store = slack.app.store.clone().with_transcripts(
        Arc::new(OneObject {
            key: String::new(),
            bytes: vec![],
        }),
        MasterKey::parse(&{
            use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
            B64.encode([27; 32])
        })
        .unwrap(),
    );
    ingress(&slack, MENTION).await;
    for _ in 0..3 {
        step(&slack, "Ev_MENTION").await;
    }
    assert_eq!(phase(&pool, "Ev_MENTION").await, "poll");
    let sent = accepted(&pool).await;
    assert_eq!(sent.len(), 1);
    let message = sent[0].1.clone();

    // Its computer was lost under the turn and the server runs it again.
    sqlx::query("UPDATE zuse_rust_task_command_queue SET attempt=2,retry_cause='runtime-process-lost' WHERE message_id=$1")
        .bind(&message)
        .execute(&pool)
        .await
        .unwrap();
    step(&slack, "Ev_MENTION").await;
    assert_eq!(phase(&pool, "Ev_MENTION").await, "poll");
    assert!(posts(&calls).is_empty());

    // Lost again, and the server leaves it to a person.
    sqlx::query("INSERT INTO zuse_rust_task_command_execution(workspace_id,command_id,session_id,message_id,fingerprint,state,error_code,presentation_ciphertext,created_at,updated_at) VALUES('ws-bob','attempt-4','session-bob',$1,'fixture','outcome-unknown','runtime-process-lost','',1,1)")
        .bind(&message)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE zuse_rust_task_command_queue SET attempt=4,state='claimed',claimed_command_id='attempt-4' WHERE message_id=$1")
        .bind(&message)
        .execute(&pool)
        .await
        .unwrap();
    for _ in 0..3 {
        step(&slack, "Ev_MENTION").await;
    }
    assert_eq!(phase(&pool, "Ev_MENTION").await, "done");
    assert_eq!(posts(&calls), [crate::intern_chat::INTERRUPTED]);
    assert_eq!(accepted(&pool).await, sent, "never sent again");
    drop(slack);
    finish(admin, pool, schema).await;
}

/// Two requests of one thread, both sent to the chat and waiting for their
/// results; the chat's transcript key.
async fn two_requests(slack: &Slack) -> ([String; 2], String) {
    link(slack).await;
    launched_chat(slack).await;
    ingress(slack, MENTION).await;
    let follow_up = task_reply("U_ADA", "Also the docs", "1793296901.000001", "Ev_SECOND");
    for _ in 0..3 {
        step(slack, "Ev_MENTION").await;
    }
    ingress(slack, &follow_up).await;
    for _ in 0..3 {
        step(slack, "Ev_SECOND").await;
    }
    let messages = accepted(&slack.pool).await;
    let runtime = slack.app.runtime.clone().unwrap();
    let data = runtime.command_data_key(CHAT.0, &bob()).await.unwrap();
    let key = data["encodedKey"].as_str().unwrap().to_owned();
    ([messages[0].1.clone(), messages[1].1.clone()], key)
}
/// The attempt at `message` as its computer last reported it.
async fn reported(
    pool: &PgPool,
    message: &str,
    kind: &str,
    state: &str,
    code: Option<&str>,
    at: (i64, Option<i64>),
) {
    let command = format!("run-{message}");
    sqlx::query(
        "INSERT INTO zuse_rust_mailboxes(workspace_id) VALUES('ws-bob') ON CONFLICT DO NOTHING",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO zuse_rust_task_command_execution(workspace_id,command_id,session_id,message_id,fingerprint,state,error_code,presentation_ciphertext,created_at,updated_at,started_at,finished_at) VALUES('ws-bob',$1,'session-bob',$2,'fixture',$3,$4,'',1,1,$5,$6) ON CONFLICT(workspace_id,command_id) DO UPDATE SET state=$3,error_code=$4,finished_at=$6")
        .bind(&command).bind(message).bind(state).bind(code).bind(at.0).bind(at.1).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO zuse_rust_mailbox_commands(workspace_id,command_id,workspace_sequence,revision,lane,fingerprint,envelope,envelope_bytes,state,accepted_at,updated_at) VALUES('ws-bob',$1,(SELECT coalesce(max(workspace_sequence),0)+1 FROM zuse_rust_mailbox_commands),1,'fixture','fixture',$2,1,'applied',2,2) ON CONFLICT(workspace_id,command_id) DO NOTHING")
        .bind(&command)
        .bind(json!({"kind":format!("zuse.session.{kind}"),"sessionId":CHAT.1}))
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE zuse_rust_task_command_queue SET state='claimed',claimed_command_id=$2 WHERE message_id=$1")
        .bind(message).bind(&command).execute(pool).await.unwrap();
}

/// SLACK-27: a person sends a waiting request now, and it joins the turn of
/// the one before it. Nothing restarted and nothing is sent again: when the
/// turn ends, each request gets one post, and the thread the answer once.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn two_requests_in_one_turn_are_answered_once() {
    let (admin, pool, schema, mut slack, calls) = fixture().await;
    let ([first, second], key) = two_requests(&slack).await;
    let sent = accepted(&pool).await;
    assert_eq!(sent.len(), 2);
    let transcript =
        json!([{"id":first,"role":"user","parts":[],"createdAt":1,"deviceId":"runtime"}]);
    let head = |results: Value| results.as_object().unwrap().clone();

    // Joined: both are in the turn that runs, and nobody hears anything yet.
    reported(&pool, &first, "run", "running", None, (10, None)).await;
    reported(&pool, &second, "steer", "running", None, (20, None)).await;
    publish_head(
        &mut slack,
        CHAT.0,
        CHAT.1,
        &key,
        1,
        transcript.clone(),
        head(json!({})),
    )
    .await;
    for event in ["Ev_MENTION", "Ev_SECOND"] {
        step(&slack, event).await;
        assert_eq!(phase(&pool, event).await, "poll");
    }
    assert!(posts(&calls).is_empty());

    // The turn ends, for both of them.
    reported(&pool, &first, "run", "completed", None, (10, Some(30))).await;
    reported(&pool, &second, "steer", "completed", None, (20, Some(30))).await;
    let answer = "Looking at the test.\nFixed the test and the docs.";
    let results = json!({
        &first: {"completedAt":30,"text":answer,"status":"completed"},
        &second: {"completedAt":30,"text":"Fixed the test and the docs.","status":"completed"},
    });
    publish_head(
        &mut slack,
        CHAT.0,
        CHAT.1,
        &key,
        2,
        transcript,
        head(results),
    )
    .await;
    // Whichever looks first.
    for event in ["Ev_SECOND", "Ev_MENTION", "Ev_SECOND", "Ev_MENTION"] {
        step(&slack, event).await;
    }
    for event in ["Ev_MENTION", "Ev_SECOND"] {
        assert_eq!(phase(&pool, event).await, "done");
    }
    let mut posted = posts(&calls);
    posted.sort();
    assert_eq!(
        posted,
        [
            "Answered together with another message in this thread.",
            answer
        ]
    );
    assert_eq!(accepted(&pool).await, sent, "neither was sent again");
    drop(slack);
    finish(admin, pool, schema).await;
}

/// SLACK-27: an older computer reports a request interrupted when another
/// message joins its turn. Nothing restarted, so nobody is told so. A request
/// its computer really cut off is still told that.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_request_another_message_joined_on_an_older_computer_never_reads_as_a_restart() {
    for joined in [true, false] {
        let (admin, pool, schema, slack, calls) = fixture().await;
        let ([first, second], _) = two_requests(&slack).await;
        let sent = accepted(&pool).await;
        let cut_off = Some("turn-interrupted");
        reported(&pool, &first, "run", "cancelled", cut_off, (10, Some(20))).await;
        // Joined: the other one's report follows. Cut off together: it had
        // joined before.
        let started = if joined { 20 } else { 15 };
        reported(&pool, &second, "steer", "running", None, (started, None)).await;
        for _ in 0..2 {
            step(&slack, "Ev_MENTION").await;
        }
        assert_eq!(phase(&pool, "Ev_MENTION").await, "done");
        let told = if joined {
            crate::runtime::messages::legacy::JOINED
        } else {
            crate::intern_chat::INTERRUPTED
        };
        assert_eq!(posts(&calls), [told]);
        assert!(!crate::runtime::messages::legacy::JOINED.contains("restart"));
        assert_eq!(accepted(&pool).await, sent, "never sent again");
        drop(slack);
        finish(admin, pool, schema).await;
    }
}

/// An Intern of #tasks on `harness` whose turn for the [`MENTION`] stands at
/// `question`, if it asked one; the mention's thread and the computer's key.
async fn asking_intern(slack: &mut Slack, harness: &str, question: Option<Value>) -> String {
    link(slack).await;
    grant_all_scopes(slack).await;
    launched_chat(slack).await;
    publish_intern_on(slack, "user-bob", "team-bot", "Team Bot", CHAT.1, harness).await;
    sqlx::query("INSERT INTO zuse_rust_slack_zappers(team_id,channel_id,channel_name,account_id,workspace_id,zapper_id) VALUES('T_WORKSPACE','C_TASKS','tasks','user-bob','ws-bob','team-bot')")
        .execute(&slack.pool)
        .await
        .unwrap();
    say(slack, "Ev_MENTION", "1793296800.000100", None, "Fix it").await;
    let message = accepted(&slack.pool).await[0].1.clone();
    let runtime = slack.app.runtime.clone().unwrap();
    let data = runtime.command_data_key(CHAT.0, &bob()).await.unwrap();
    let key = data["encodedKey"].as_str().unwrap().to_owned();
    let mut said = vec![json!({"kind":"text","id":"t0","text":"Which color?"})];
    said.extend(question.map(|question| {
        json!({"kind":"input","id":"req-1","requestId":"req-1","resolved":false,"questions":[question]})
    }));
    let transcript = json!([
        {"id":message,"role":"user","parts":[],"createdAt":1,"deviceId":"runtime"},
        {"id":"reply","role":"assistant","parts":said,"createdAt":2,"deviceId":"runtime"}
    ]);
    publish_head(
        slack,
        CHAT.0,
        CHAT.1,
        &key,
        1,
        transcript,
        Default::default(),
    )
    .await;
    key
}
fn in_tasks(event: &str, ts: &str, thread: Option<&str>, text: &str) -> String {
    let mut body: Value = serde_json::from_str(MENTION).unwrap();
    body["event_id"] = json!(event);
    body["event"]["channel"] = json!("C_TASKS");
    body["event"]["text"] = json!(format!("<@U_ZUSE> {text}"));
    body["event"]["ts"] = json!(ts);
    if let Some(thread) = thread {
        body["event"]["thread_ts"] = json!(thread);
    }
    body.to_string()
}
/// A mention in #tasks, until its request was handed over.
async fn say(slack: &Slack, event: &str, ts: &str, thread: Option<&str>, text: &str) {
    // Slack delivers it twice.
    for _ in 0..2 {
        ingress(slack, &in_tasks(event, ts, thread, text)).await;
    }
    for _ in 0..2 {
        step(slack, event).await;
    }
}
/// What the computer was told of its question, each time.
async fn responses(slack: &Slack, key: &str) -> Vec<Value> {
    let key = zuse_cloud_runtime::mailbox::CommandKey::parse(key).unwrap();
    let envelopes: Vec<Value> = sqlx::query_scalar("SELECT envelope FROM zuse_rust_mailbox_commands WHERE envelope->>'kind'='zuse.session.respond-input' ORDER BY workspace_sequence")
        .fetch_all(&slack.pool)
        .await
        .unwrap();
    envelopes
        .into_iter()
        .map(|envelope| {
            let plain = key.decrypt(&serde_json::from_value(envelope).unwrap());
            let command: Value = serde_json::from_slice(&plain.unwrap()).unwrap();
            command["payload"].clone()
        })
        .collect()
}
fn color() -> Value {
    json!({"id":"q1","header":"Codex question","question":"Which color?","options":["Red","Blue"]})
}

/// SLACK-28: an Intern on Codex waits for an answer to one thread's question,
/// maybe for good, and another thread mentions it. The mention is accepted
/// and the question closes, once; an answer that comes after all is a message
/// like any other, in its own words.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_mention_elsewhere_closes_an_unanswered_codex_question_once() {
    let (admin, pool, schema, mut slack, _) = fixture().await;
    let key = asking_intern(&mut slack, "codex", Some(color())).await;
    say(&slack, "Ev_OTHER", "1793296850.000100", None, "Fix CI").await;
    let dismissed = json!({"kind":"respondInput","requestId":"req-1","answers":[]});
    assert_eq!(responses(&slack, &key).await, [dismissed.clone()]);
    assert_eq!(accepted(&pool).await.len(), 2);

    // The step is repeated, and somebody else asks too.
    sqlx::query("UPDATE zuse_rust_slack_jobs SET phase='enqueue' WHERE event_id='Ev_OTHER'")
        .execute(&pool)
        .await
        .unwrap();
    step(&slack, "Ev_OTHER").await;
    say(
        &slack,
        "Ev_THIRD",
        "1793296860.000100",
        None,
        "And the docs",
    )
    .await;
    assert_eq!(accepted(&pool).await.len(), 3);

    // The computer has not said yet that the question is closed.
    let root = Some("1793296800.000100");
    say(&slack, "Ev_LATE", "1793296870.000100", root, "Red").await;
    assert_eq!(responses(&slack, &key).await, [dismissed]);
    let kept = accepted(&pool).await;
    let late = format!("cloud-slack-{}", hash("T_WORKSPACE:Ev_LATE"));
    assert_eq!(kept.len(), 4);
    assert_eq!(
        (kept[3].0.as_str(), kept[3].2.as_deref()),
        (&*late, Some("chat"))
    );
    let payload: String =
        sqlx::query_scalar("SELECT payload FROM zuse_rust_slack_jobs WHERE event_id='Ev_LATE'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let sent: Event = slack
        .open(&job_context("T_WORKSPACE", "Ev_LATE"), &payload)
        .unwrap();
    let sent = zuse_protocol::slack::InternRequest::parse(&sent.text).unwrap();
    assert_eq!(sent.text, "Red");
    drop(slack);
    finish(admin, pool, schema).await;
}

/// SLACK-28: what a mention elsewhere never closes. It waits, as before.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_mention_elsewhere_closes_nothing_else() {
    let mut approval = color();
    approval["approvalPrompt"] = json!({
        "persistentAllowed":false,"action":{"kind":"command","command":"make","cwd":null},
        "allowLabel":"Yes","denyLabel":"No"
    });
    for (harness, question) in [
        ("claude-code", Some(color())),
        ("codex", Some(approval)),
        // Software from before 0.29.5 shows Codex's question as text.
        ("codex", None),
    ] {
        let (admin, pool, schema, mut slack, _) = fixture().await;
        let key = asking_intern(&mut slack, harness, question).await;
        say(&slack, "Ev_OTHER", "1793296850.000100", None, "Fix CI").await;
        assert_eq!(responses(&slack, &key).await, Vec::<Value>::new());
        assert_eq!(accepted(&pool).await.len(), 2);
        drop(slack);
        finish(admin, pool, schema).await;
    }
}

/// SLACK-28: a reply in the thread that was asked is the answer, and a
/// mention that is not accepted closes nothing.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_question_closes_only_for_a_message_that_was_accepted() {
    let (admin, pool, schema, mut slack, _) = fixture().await;
    let key = asking_intern(&mut slack, "codex", Some(color())).await;
    let config: Value = sqlx::query_scalar("UPDATE api_cloud_workspaces w SET request_config=w.request_config-'commandDeliveryMode'-'rustCommandAdmissionVersion' FROM api_cloud_workspaces old WHERE w.workspace_id='ws-bob' AND old.workspace_id=w.workspace_id RETURNING old.request_config")
        .fetch_one(&pool)
        .await
        .unwrap();
    ingress(
        &slack,
        &in_tasks("Ev_OTHER", "1793296850.000100", None, "Fix CI"),
    )
    .await;
    step(&slack, "Ev_OTHER").await;
    sqlx::query("UPDATE zuse_rust_slack_jobs SET next_at=0 WHERE event_id='Ev_OTHER'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(slack.work_once().await.is_err());
    assert_eq!(accepted(&pool).await.len(), 1);
    assert_eq!(responses(&slack, &key).await, Vec::<Value>::new());
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=$1 WHERE workspace_id='ws-bob'")
        .bind(config)
        .execute(&pool)
        .await
        .unwrap();

    let root = Some("1793296800.000100");
    say(&slack, "Ev_ANSWER", "1793296870.000100", root, "2").await;
    let answers = json!([{"questionId":"q1","labels":["Blue"]}]);
    assert_eq!(
        responses(&slack, &key).await,
        [json!({"kind":"respondInput","requestId":"req-1","answers":answers})]
    );
    assert_eq!(accepted(&pool).await.len(), 1, "no message of its own");
    drop(slack);
    finish(admin, pool, schema).await;
}
