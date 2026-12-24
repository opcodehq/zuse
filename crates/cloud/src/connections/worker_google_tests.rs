//! Google sign-in for Antigravity: Google's page only, agy's own token file,
//! a pasted code handed over once, and nothing left in the temporary home.
use super::*;
use crate::crypto::MasterKey;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use zuse_protocol::cloud_computers::AgentId;

const GOOGLE_URL: &str = "https://accounts.google.com/o/oauth2/auth?access_type=offline&client_id=fixture&response_type=code";
const TOKEN: &str =
    r#"{"token":{"access_token":"fixture-access","refresh_token":"fixture-refresh"}}"#;

fn google_job() -> AuthJob {
    AuthJob {
        agent: "antigravity".into(),
        method: "google-sign-in".into(),
        secret: Zeroizing::new(String::new()),
        timeout_seconds: 30,
        refresh: false,
        codes: None,
    }
}
fn credential(path: &str, contents: &str) -> Value {
    json!({"formatVersion":1,"agent":"antigravity","method":"google-sign-in","tokenFile":{"tokenPath":path,"contents":contents},"providerAccountId":"google-subject","accountLabel":"person@example.test","expiresAt":null})
}

#[test]
fn antigravity_challenges_are_googles_consent_page_without_a_device_code() {
    let event = challenge("antigravity", GOOGLE_URL, "").unwrap();
    assert_eq!(event.url, GOOGLE_URL);
    assert!(event.code.is_empty());
    for url in [
        "https://accounts.google.com.attacker.example/o/oauth2/auth?x=1",
        "http://accounts.google.com/o/oauth2/auth?x=1",
        "https://user:pw@accounts.google.com/o/oauth2/auth?x=1",
        "https://accounts.google.com/o/oauth2/auth?x=1#fragment",
        "https://accounts.google.com/ServiceLogin",
        "https://auth.x.ai/device",
    ] {
        assert!(challenge("antigravity", url, "").is_err(), "{url}");
    }
    // A Google sign-in never carries a device code, and Google's page is not
    // a valid challenge for another agent.
    assert!(challenge("antigravity", GOOGLE_URL, "ABCD-1234").is_err());
    assert!(challenge("grok", GOOGLE_URL, "ABCD-1234").is_err());
}

#[test]
fn verified_google_sign_in_keeps_the_token_file_as_is() {
    let verified = verified(
        &google_job(),
        credential(zuse_protocol::cloud_auth::antigravity::TOKEN_FILE, TOKEN),
    )
    .unwrap();
    assert_eq!(verified.account_id.as_deref(), Some("google-subject"));
    assert_eq!(
        verified.account_label.as_deref(),
        Some("person@example.test")
    );
    assert_eq!(verified.expires_at, None);
    let stored: Value = serde_json::from_str(&verified.credential).unwrap();
    assert_eq!(stored["tokenFile"]["contents"], TOKEN);
}

#[test]
fn verified_google_sign_in_refuses_paths_outside_agys_folder_and_files_without_a_refresh_token() {
    for (path, contents) in [
        ("../.ssh/authorized_keys", TOKEN),
        ("/etc/passwd", TOKEN),
        ("antigravity-cli/../../x", TOKEN),
        (
            zuse_protocol::cloud_auth::antigravity::TOKEN_FILE,
            r#"{"token":{"access_token":"only-access"}}"#,
        ),
        (zuse_protocol::cloud_auth::antigravity::TOKEN_FILE, ""),
    ] {
        assert!(
            verified(&google_job(), credential(path, contents)).is_err(),
            "{path}"
        );
    }
    let mut extra = credential(zuse_protocol::cloud_auth::antigravity::TOKEN_FILE, TOKEN);
    extra["tokenFile"]["copyTo"] = json!("/tmp/elsewhere");
    assert!(verified(&google_job(), extra).is_err());
    let mut expiring = credential(zuse_protocol::cloud_auth::antigravity::TOKEN_FILE, TOKEN);
    expiring["expiresAt"] = json!(chrono::Utc::now().timestamp_millis() + 3_600_000);
    assert!(verified(&google_job(), expiring).is_err());
}

#[test]
fn stale_sign_in_folders_are_swept_and_others_are_left_alone() {
    let parent = tempfile::tempdir().unwrap();
    let stale = parent.path().join(format!("{SIGN_IN_SCRATCH_PREFIX}old"));
    std::fs::create_dir(&stale).unwrap();
    std::fs::write(stale.join("antigravity-oauth-token"), TOKEN).unwrap();
    // Two hours old, not "older than now": a wall clock set back a little
    // makes a folder from this instant one from the future.
    let old = std::time::SystemTime::now() - Duration::from_secs(2 * 3600);
    std::fs::File::open(&stale)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let unrelated = parent.path().join("zuse-auth-socket");
    std::fs::create_dir(&unrelated).unwrap();
    sweep_sign_in_scratch(parent.path(), Duration::from_secs(3600));
    assert!(!stale.exists());
    assert!(unrelated.exists());
    // A folder in use (younger than the limit) survives.
    let live = SignInScratch::create_in(parent.path()).unwrap();
    sweep_sign_in_scratch(parent.path(), Duration::from_secs(3600));
    assert!(live.path().exists());
    let path = live.path().to_owned();
    drop(live);
    assert!(!path.exists());
}

const FAKE_AGY: &str = r#"#!/usr/bin/env python3
import json, os, sys
from pathlib import Path
assert sys.argv[1:] == ['acp', '--login']
gemini = Path(os.environ['GEMINI_HOME'])
print('Open this link in a browser to log in with Google:')
print('  https://accounts.google.com/o/oauth2/auth?access_type=offline&client_id=fixture&response_type=code')
print('Then paste the authorization code, or the full URL of the page you land on, and press Enter:', flush=True)
code = sys.stdin.readline().strip()
if code != 'fixture-pasted-code':
    sys.exit(4)
target = gemini / 'antigravity-cli' / 'antigravity-oauth-token'
target.parent.mkdir(parents=True, exist_ok=True)
target.write_text(json.dumps({'token': {'access_token': 'fixture-access', 'refresh_token': 'fixture-refresh'}}))
"#;

/// Rust worker → auth-driver.py → a fake `agy acp --login` under a PTY.
#[tokio::test]
async fn command_driver_relays_the_pasted_code_and_wipes_the_sign_in_home() {
    if !Path::new("/usr/bin/python3").is_file() {
        return;
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../infra/cloud/auth-driver.py");
    let script = script.canonicalize().unwrap();
    let root = tempfile::tempdir().unwrap();
    let fake = root.path().join("agy");
    std::fs::write(&fake, FAKE_AGY).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let scratch = root.path().join("scratch");
    std::fs::create_dir(&scratch).unwrap();
    let driver = CommandDriver::new(&script)
        .unwrap()
        .with_binary("ZUSE_AUTH_ANTIGRAVITY_BINARY", &fake)
        .with_scratch_parent(&scratch);
    let (code_sender, code_receiver) = mpsc::channel(1);
    let mut job = google_job();
    job.codes = Some(code_receiver);
    let (events, mut challenges) = mpsc::channel(4);
    let relay = tokio::spawn(async move {
        let event: DeviceChallenge = challenges.recv().await.expect("Google page shown");
        assert!(
            event
                .url
                .starts_with("https://accounts.google.com/o/oauth2/auth?")
        );
        assert!(event.code.is_empty());
        code_sender
            .send(Zeroizing::new("fixture-pasted-code".into()))
            .await
            .unwrap();
    });
    let verified = driver.execute(job, events).await.unwrap();
    relay.await.unwrap();
    let stored: Value = serde_json::from_str(&verified.credential).unwrap();
    assert_eq!(
        stored["tokenFile"]["tokenPath"],
        zuse_protocol::cloud_auth::antigravity::TOKEN_FILE
    );
    assert_eq!(
        zuse_protocol::cloud_auth::antigravity::refresh_token(
            stored["tokenFile"]["contents"].as_str().unwrap()
        )
        .as_deref(),
        Some("fixture-refresh")
    );
    assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0);

    // A wrong code fails the sign-in and still leaves nothing behind.
    let (code_sender, code_receiver) = mpsc::channel(1);
    let mut job = google_job();
    job.codes = Some(code_receiver);
    let (events, mut challenges) = mpsc::channel(4);
    let relay = tokio::spawn(async move {
        challenges.recv().await.unwrap();
        code_sender
            .send(Zeroizing::new("wrong-code".into()))
            .await
            .unwrap();
    });
    assert_eq!(
        driver.execute(job, events).await.err(),
        Some("auth_login_failed")
    );
    relay.await.unwrap();
    assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0);
}

#[tokio::test]
async fn google_sign_in_is_never_refreshed_on_the_server() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../infra/cloud/auth-driver.py");
    let driver = CommandDriver::new(&script.canonicalize().unwrap()).unwrap();
    let mut job = google_job();
    job.refresh = true;
    job.secret = Zeroizing::new(credential("antigravity-cli/x", TOKEN).to_string());
    let (events, _) = mpsc::channel(1);
    assert_eq!(
        driver.execute(job, events).await.err(),
        Some("auth_method_unsupported")
    );
}

/// Waits for the pasted code exactly like `agy acp --login`, without a CLI.
struct PasteDriver;
#[async_trait::async_trait]
impl AuthDriver for PasteDriver {
    async fn execute(
        &self,
        mut job: AuthJob,
        events: mpsc::Sender<DeviceChallenge>,
    ) -> Result<VerifiedConnection, &'static str> {
        assert_eq!(job.method, "google-sign-in");
        events
            .send(challenge("antigravity", GOOGLE_URL, "")?)
            .await
            .unwrap();
        let code = job.codes.as_mut().unwrap().recv().await.unwrap();
        assert_eq!(code.as_str(), "4/fixture-code");
        verified(
            &job,
            credential(zuse_protocol::cloud_auth::antigravity::TOKEN_FILE, TOKEN),
        )
    }
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn google_sign_in_takes_one_pasted_code_from_its_own_person_and_stores_the_token_file() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated PostgreSQL required");
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("localhost" | "127.0.0.1" | "::1")
    ));
    let admin = sqlx::PgPool::connect(&url).await.unwrap();
    let schema = format!("google_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let search = schema.clone();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .after_connect(move |c, _| {
            let search = search.clone();
            Box::pin(async move {
                sqlx::query(&format!("SET search_path={search}"))
                    .execute(c)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    for migration in [
        include_str!("../../migrations/0009_computers.sql"),
        include_str!("../../migrations/0024_credential_delivery_journal.sql"),
        include_str!("../../migrations/0036_harness_bundles.sql"),
        include_str!("../../migrations/0086_antigravity_connections.sql"),
        include_str!("../../migrations/0089_member_agent_connections.sql"),
    ] {
        sqlx::raw_sql(migration).execute(&pool).await.unwrap();
    }
    let key = MasterKey::parse(&B64.encode([91; 32])).unwrap();
    let control = Arc::new(ConnectionControl::from_pool(
        pool.clone(),
        key,
        vec!["person".into(), "organization:team".into()],
    ));
    let now = chrono::Utc::now().timestamp_millis();
    let request = |key: &str| StartConnectionLogin {
        owner: None,
        agent: AgentId::Antigravity,
        connection_id: None,
        idempotency_key: key.into(),
    };
    // In an organization workspace an Antigravity sign-in is the member's
    // own row, never a shared one.
    let mut shared = request("shared");
    shared.owner = Some(ConnectionOwner::Shared);
    let refused = control
        .start_login("organization:team", "person", shared, now)
        .await
        .unwrap_err();
    assert_eq!(refused.code, "shared_connections_must_be_api_keys");
    let own = control
        .start_login("organization:team", "person", request("org"), now)
        .await
        .unwrap();
    let member: Option<String> =
        sqlx::query_scalar("SELECT member_id FROM cloud_agent_connections WHERE connection_id=$1")
            .bind(&own.connection_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(member.as_deref(), Some("person"));
    // The worker below should pick up only the personal login.
    control
        .cancel("organization:team", &own.operation_id, now)
        .await
        .unwrap();

    let login = control
        .start_login("person", "person", request("mine"), now)
        .await
        .unwrap();
    assert_eq!(login.agent, AgentId::Antigravity);
    assert!(login.expires_at <= now + 5 * 60_000);
    let method: String =
        sqlx::query_scalar("SELECT method FROM cloud_agent_connections WHERE connection_id=$1")
            .bind(&login.connection_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(method, "google-sign-in");
    // No page yet: nothing to paste into.
    let early = control
        .submit_code(
            "person",
            "person",
            &login.operation_id,
            SubmitLoginCode {
                code: "4/fixture-code".into(),
            },
            now,
        )
        .await
        .unwrap_err();
    assert_eq!(early.code, "agent_login_not_waiting_for_code");

    let worker = {
        let control = control.clone();
        tokio::spawn(async move { control.work_once(&PasteDriver).await.unwrap() })
    };
    let mut shown = None;
    for _ in 0..80 {
        let operation = control
            .operation(
                "person",
                &login.operation_id,
                chrono::Utc::now().timestamp_millis(),
            )
            .await
            .unwrap();
        if operation.awaiting_code {
            shown = Some(operation);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let shown = shown.expect("Google page recorded");
    assert_eq!(shown.verification_url.as_deref(), Some(GOOGLE_URL));
    assert_eq!(shown.verification_code, None);
    // Another person (even with the operation id) cannot answer.
    let other = control
        .submit_code(
            "person",
            "someone-else",
            &login.operation_id,
            SubmitLoginCode {
                code: "4/attacker".into(),
            },
            chrono::Utc::now().timestamp_millis(),
        )
        .await
        .unwrap_err();
    assert_eq!(other.code, "agent_login_other_person");
    let sent = control
        .submit_code(
            "person",
            "person",
            &login.operation_id,
            SubmitLoginCode {
                code: " 4/fixture-code ".into(),
            },
            chrono::Utc::now().timestamp_millis(),
        )
        .await
        .unwrap();
    assert!(!sent.awaiting_code);
    // Sealed at rest, never the plain code.
    let sealed: Option<String> = sqlx::query_scalar(
        "SELECT operation_ciphertext FROM cloud_auth_operations WHERE operation_id=$1",
    )
    .bind(&login.operation_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(sealed.is_none_or(|s| !s.contains("fixture-code")));
    // A second code for the same page is refused once one is waiting.
    let again = control
        .submit_code(
            "person",
            "person",
            &login.operation_id,
            SubmitLoginCode {
                code: "4/second".into(),
            },
            chrono::Utc::now().timestamp_millis(),
        )
        .await;
    assert_eq!(again.unwrap_err().code, "agent_login_not_waiting_for_code");
    assert!(worker.await.unwrap());

    let done = control
        .operation(
            "person",
            &login.operation_id,
            chrono::Utc::now().timestamp_millis(),
        )
        .await
        .unwrap();
    assert_eq!(done.state, LoginState::Connected);
    let (state, account, code): (String, Option<String>, Option<String>) = sqlx::query_as("SELECT c.state,c.provider_account_id,o.operation_ciphertext FROM cloud_agent_connections c JOIN cloud_auth_operations o ON o.connection_id=c.connection_id WHERE o.operation_id=$1")
        .bind(&login.operation_id).fetch_one(&pool).await.unwrap();
    assert_eq!(state, "connected");
    assert_eq!(account.as_deref(), Some("google-subject"));
    assert_eq!(code, None);

    // Delivery hands the machine agy's file, never a bare token or refresh.
    let delivered = control
        .credential(
            "person",
            &login.connection_id,
            "antigravity",
            false,
            Arc::new(PasteDriver),
        )
        .await
        .unwrap();
    assert_eq!(
        delivered.kind,
        zuse_protocol::cloud_auth::antigravity::CREDENTIAL_KIND
    );
    let file: zuse_protocol::cloud_auth::antigravity::TokenFile =
        serde_json::from_str(&delivered.secret).unwrap();
    assert_eq!(file.contents, TOKEN);
    assert_eq!(
        file.token_path,
        zuse_protocol::cloud_auth::antigravity::TOKEN_FILE
    );

    // An agy-reported sign-out needs a new sign-in; the server never refreshes.
    let Err(forced) = control
        .credential(
            "person",
            &login.connection_id,
            "antigravity",
            true,
            Arc::new(PasteDriver),
        )
        .await
    else {
        panic!("a sign-out must not be refreshed");
    };
    assert_eq!(forced.code, "agent_connection_reconnect_required");
    let state: String =
        sqlx::query_scalar("SELECT state FROM cloud_agent_connections WHERE connection_id=$1")
            .bind(&login.connection_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(state, "reconnect-required");
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}
