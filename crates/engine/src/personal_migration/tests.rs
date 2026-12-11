use super::*;
use axum::{Json, Router, extract::State, http::HeaderMap, http::StatusCode, routing::post};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[derive(Clone)]
struct Cloud {
    calls: Arc<AtomicUsize>,
    /// What the endpoint answers: "ok", "disabled" or "running".
    mode: Arc<std::sync::Mutex<&'static str>>,
}

async fn migrate(
    State(cloud): State<Cloud>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> (StatusCode, Json<serde_json::Value>) {
    cloud.calls.fetch_add(1, Ordering::SeqCst);
    assert_eq!(headers["x-zuse-workspace"], "personal");
    assert!(
        headers["authorization"]
            .to_str()
            .unwrap()
            .starts_with("Bearer fixture.")
    );
    assert_eq!(body["idempotencyKey"], "personal-migration-alice");
    assert_eq!(body["name"], "alice's workspace");
    match *cloud.mode.lock().unwrap() {
        "disabled" => (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({"error":"personal_workspace_migration_disabled"})),
        ),
        "running" => (
            StatusCode::CONFLICT,
            Json(serde_json::json!({"error":"personal_migration_computers_running"})),
        ),
        _ => (
            StatusCode::OK,
            Json(serde_json::json!({
                "workspace": {"id":"org_alice","name":"alice's workspace","role":"owner","membershipId":"om_alice"},
                "migrated": true,
            })),
        ),
    }
}

async fn cloud(mode: &'static str) -> (String, Cloud) {
    let state = Cloud {
        calls: Arc::default(),
        mode: Arc::new(std::sync::Mutex::new(mode)),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new()
        .route("/v1/workspaces/migrate-personal", post(migrate))
        .with_state(state.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (origin, state)
}

#[tokio::test]
async fn personal_migration_runs_once_and_selects_the_returned_workspace() {
    let root = tempfile::tempdir().unwrap();
    let account = Account::fixture_signed_in(root.path(), "http://127.0.0.1:1".into(), "alice");
    let account_dir = root.path().join("account");
    let (origin, cloud) = cloud("ok").await;
    let http = reqwest::Client::new();

    let outcome = run_once(&account, &http, &origin, &account_dir).await;
    assert_eq!(
        outcome,
        Outcome::Migrated {
            organization: "org_alice".into()
        }
    );
    assert_eq!(account.selected_workspace().as_deref(), Some("org_alice"));
    assert_eq!(account.selected_membership().as_deref(), Some("om_alice"));

    // Selected now, and recorded: neither another attempt nor a relaunch
    // (even after switching back to the legacy space) asks again.
    assert_eq!(
        run_once(&account, &http, &origin, &account_dir).await,
        Outcome::NotNeeded
    );
    account
        .publish_workspace_selection(
            "alice",
            &zuse_protocol::workspace_account::WorkspaceId::LegacyPersonal,
            None,
        )
        .unwrap();
    let reopened = Account::open(root.path()).unwrap();
    assert_eq!(
        run_once(&reopened, &http, &origin, &account_dir).await,
        Outcome::NotNeeded
    );
    assert_eq!(cloud.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        read_marker(&account_dir)["alice"],
        Entry::Migrated {
            organization_id: "org_alice".into(),
            membership_id: "om_alice".into()
        }
    );
}

#[tokio::test]
async fn personal_migration_survives_offline_and_retries_later() {
    let root = tempfile::tempdir().unwrap();
    let account = Account::fixture_signed_in(root.path(), "http://127.0.0.1:1".into(), "alice");
    let account_dir = root.path().join("account");
    let http = reqwest::Client::new();
    // Nothing listens on this port: offline.
    let offline = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    };
    assert_eq!(
        run_once(&account, &http, &offline, &account_dir).await,
        Outcome::Retry
    );
    assert_eq!(account.selected_workspace(), None);
    assert!(read_marker(&account_dir).is_empty());

    // A running cloud computer is retried too, without recording anything.
    let (origin, cloud) = cloud("running").await;
    assert_eq!(
        run_once(&account, &http, &origin, &account_dir).await,
        Outcome::Retry
    );
    assert!(read_marker(&account_dir).is_empty());

    *cloud.mode.lock().unwrap() = "ok";
    assert_eq!(
        run_once(&account, &http, &origin, &account_dir).await,
        Outcome::Migrated {
            organization: "org_alice".into()
        }
    );
    assert_eq!(account.selected_workspace().as_deref(), Some("org_alice"));
    assert_eq!(cloud.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn personal_migration_is_inert_until_the_cloud_enables_it() {
    let root = tempfile::tempdir().unwrap();
    let account = Account::fixture_signed_in(root.path(), "http://127.0.0.1:1".into(), "alice");
    let account_dir = root.path().join("account");
    let (origin, cloud) = cloud("disabled").await;
    let http = reqwest::Client::new();
    assert_eq!(
        run_once(&account, &http, &origin, &account_dir).await,
        Outcome::Disabled
    );
    assert_eq!(account.selected_workspace(), None);
    assert!(read_marker(&account_dir).is_empty());

    // An account already in a workspace is never asked about.
    account
        .publish_workspace_membership("alice", "org_existing", "om_existing")
        .unwrap();
    assert_eq!(
        run_once(&account, &http, &origin, &account_dir).await,
        Outcome::NotNeeded
    );
    assert_eq!(cloud.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn personal_migration_names_the_workspace_after_the_person() {
    let user = |name: Option<&str>, email: &str| UserProfile {
        id: "u".into(),
        email: email.into(),
        name: name.map(Into::into),
    };
    assert_eq!(
        workspace_name(&user(Some("Ada Lovelace"), "ada@example.test")),
        "Ada Lovelace's workspace"
    );
    assert_eq!(
        workspace_name(&user(None, "ada@example.test")),
        "ada's workspace"
    );
    assert_eq!(workspace_name(&user(Some("  "), "@x")), "My workspace");
    let long = workspace_name(&user(Some(&"x".repeat(100)), "a@b"));
    assert_eq!(long.chars().count(), 64);
    assert!(long.ends_with("'s workspace"));
}
