//! Claude plan usage against a mock provider and a stand-in for the CLI:
//! whose tokens a check asks with, who renews them, and when one is due.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::provider_tests::{MockServer, accounts_with, mocked, rows, write};
use super::*;

const CLAUDE: HarnessId = HarnessId::ClaudeCode;
/// An expiry no test reaches, and one before every test.
const LATER: i64 = 4_000_000_000_000;
const PAST: i64 = 1_000;

/// Answers usage checks, after refusing the first `refused` of them, and
/// renews any token to "renewed".
async fn usage_server(refused: usize) -> MockServer {
    let checks = AtomicUsize::new(0);
    MockServer::start(move |_, path, _| match path {
        "/api/oauth/usage" if checks.fetch_add(1, Ordering::SeqCst) < refused => (401, "{}".into()),
        "/api/oauth/usage" => {
            let resets = (Utc::now() + chrono::Duration::hours(2)).to_rfc3339();
            let usage = serde_json::json!({
                "five_hour": { "utilization": 62.0, "resets_at": resets },
                "seven_day": { "utilization": 35.0, "resets_at": resets },
            });
            (200, usage.to_string())
        }
        _ => {
            let token = serde_json::json!({
                "access_token": "renewed",
                "refresh_token": "renewed-refresh",
                "expires_in": 28_800,
            });
            (200, token.to_string())
        }
    })
    .await
}

fn login(name: &str, expires_at: i64) -> serde_json::Value {
    serde_json::json!({
        "claudeAiOauth": {
            "accessToken": name,
            "refreshToken": format!("{name}-refresh"),
            "expiresAt": expires_at,
        },
        "mcpOAuth": { "server": "keep" },
    })
}

/// What the CLI leaves of a login the provider has ended.
fn signed_out() -> serde_json::Value {
    serde_json::json!({
        "claudeAiOauth": { "accessToken": "", "refreshToken": "", "expiresAt": 0 },
    })
}

fn identity(account: &str) -> String {
    serde_json::json!({
        "oauthAccount": { "accountUuid": account, "emailAddress": "ada@example.com" },
    })
    .to_string()
}

fn save(accounts: &AgentAccounts, account: &str, credentials: serde_json::Value) -> Slot {
    let slot = Slot {
        id: slot_id_for(CLAUDE, account),
        harness: CLAUDE,
        account_key: account.into(),
        profile: SlotProfile {
            email: "ada@example.com".into(),
            display_name: None,
            organization: None,
            plan: None,
            auth_kind: AgentAuthKind::Oauth,
        },
        credentials,
        claude_config: None,
        saved_at: 1,
        created_at: Some(1),
        store_key: None,
    };
    accounts.write_slot(&slot).unwrap();
    slot
}

fn saved(accounts: &AgentAccounts, account: &str) -> serde_json::Value {
    accounts
        .read_slots(CLAUDE)
        .into_iter()
        .find(|slot| slot.account_key == account)
        .unwrap()
        .credentials
}

fn sign_in_cli(config: &AgentAccountsConfig, account: &str, credentials: serde_json::Value) {
    write(&config.claude_config_file, &identity(account));
    write(&config.claude_creds_file(), &credentials.to_string());
}

/// Signs `slot`'s chats in as `account`; returns their credentials file.
fn sign_in_chats(
    accounts: &AgentAccounts,
    slot: &Slot,
    account: &str,
    credentials: serde_json::Value,
) -> PathBuf {
    let home = accounts.chat_home(CLAUDE, &slot.id);
    write(&home.join(".claude.json"), &identity(account));
    let file = home.join(".credentials.json");
    write(&file, &credentials.to_string());
    file
}

fn used(account: &AgentAccount) -> Vec<f32> {
    account
        .usage_windows
        .iter()
        .map(|window| window.used_fraction)
        .collect()
}

/// Chats renew their account's tokens in a home of their own, which kills the
/// saved ones: a check must use theirs, and must not spend the dead ones.
#[tokio::test]
async fn usage_is_checked_with_the_tokens_chats_renewed() {
    for (account, chats, asked) in [
        ("acct-ada", login("chat", LATER), "chat"),
        // `/login` in a chat can leave someone else's tokens there.
        ("acct-bob", login("chat", LATER), "saved"),
        ("acct-ada", login("chat", PAST), "saved"),
        ("acct-ada", signed_out(), "saved"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = usage_server(0).await;
        let (accounts, _) = accounts_with(dir.path(), mocked(&server.base));
        let slot = save(&accounts, "acct-ada", login("saved", LATER - 1));
        sign_in_chats(&accounts, &slot, account, chats);

        let row = &rows(&accounts.list(true).await.unwrap(), CLAUDE)[0];
        assert_eq!(row.usage_error, None);
        assert_eq!(used(row), [0.62, 0.35]);
        assert_eq!(*lock(&server.bearers), [asked]);
        assert_eq!(*lock(&server.hits), ["GET /api/oauth/usage"]);
        // Changing them would restart the account's running chats.
        assert_eq!(saved(&accounts, "acct-ada"), slot.credentials);
    }
}

#[tokio::test]
async fn a_saved_login_no_cli_runs_on_is_renewed_by_zuse() {
    let dir = tempfile::tempdir().unwrap();
    let server = usage_server(1).await;
    let (accounts, _) = accounts_with(dir.path(), mocked(&server.base));
    save(&accounts, "acct-ada", login("old", PAST));

    let row = &rows(&accounts.list(true).await.unwrap(), CLAUDE)[0];
    assert_eq!(row.usage_error, None);
    assert_eq!(*lock(&server.bearers), ["old", "renewed"]);
    let saved = saved(&accounts, "acct-ada");
    assert_eq!(saved["claudeAiOauth"]["accessToken"], "renewed");
    assert_eq!(saved["mcpOAuth"]["server"], "keep");
}

/// Installing the saved tokens after a chat renewed them would sign the CLI
/// in with dead ones.
#[tokio::test]
async fn switching_to_an_account_installs_its_newest_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let (accounts, config) = accounts_with(dir.path(), ProbeEndpoints::default());
    let slot = save(&accounts, "acct-ada", login("dead", PAST));
    sign_in_chats(&accounts, &slot, "acct-ada", login("chat", LATER));

    accounts.activate(CLAUDE, &slot.id).await.unwrap();
    let live = read_json(&config.claude_creds_file()).unwrap();
    assert_eq!(live["claudeAiOauth"], login("chat", LATER)["claudeAiOauth"]);
}

/// The app can go away while a login is being renewed, which works once.
#[tokio::test]
async fn a_check_finishes_after_its_request_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let server = usage_server(1).await;
    let (accounts, _) = accounts_with(dir.path(), mocked(&server.base));
    save(&accounts, "acct-ada", login("old", PAST));

    let dropped = tokio::time::timeout(Duration::ZERO, accounts.list(true)).await;
    assert!(dropped.is_err());
    for _ in 0..200 {
        let row = &rows(&accounts.list(false).await.unwrap(), CLAUDE)[0];
        if !row.usage_windows.is_empty() {
            assert_eq!(used(row), [0.62, 0.35]);
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the check stopped with its request");
}

#[cfg(unix)]
mod renewed_by_the_cli {
    use super::super::provider_tests::script;
    use super::*;

    const EXPIRED: &str = "Session expired — it refreshes the next time claude runs";

    /// Accounts whose Claude CLI is the shell script `cli`. It must not write
    /// where `CLAUDE_CONFIG_DIR` points: the tests may inherit a real login.
    fn accounts_with_cli(
        dir: &Path,
        base: &str,
        cli: &str,
    ) -> (AgentAccounts, AgentAccountsConfig) {
        let config = AgentAccountsConfig {
            renew_claude_with_cli: true,
            ..AgentAccountsConfig::isolated(dir)
        };
        let accounts =
            AgentAccounts::with_endpoints(config.clone(), mocked(base), Default::default());
        let runs = dir.join("runs");
        let cli = format!("#!/bin/sh\necho run >> '{}'\n{cli}\n", runs.display());
        accounts.override_cli(CLAUDE, script(dir, "claude", &cli));
        (accounts, config)
    }

    /// Saves what [`renews`] prepared, then stays until its input closes.
    const RENEW: &str =
        r#"here=$(dirname "$0")/..; cp "$here/renewed.json" "$(cat "$here/login")"; cat"#;

    /// Has the CLI save `renewed` in `file` when it runs.
    fn renews(dir: &Path, file: &Path, renewed: &serde_json::Value) {
        write(&dir.join("renewed.json"), &renewed.to_string());
        write(&dir.join("login"), &file.display().to_string());
    }

    fn runs(dir: &Path) -> usize {
        let runs = std::fs::read_to_string(dir.join("runs"));
        runs.unwrap_or_default().lines().count()
    }

    /// Zuse can sit open for days without the terminal's CLI running, and
    /// its login expires within hours.
    #[tokio::test]
    async fn an_expired_live_login_is_renewed_and_shared() {
        let dir = tempfile::tempdir().unwrap();
        let server = usage_server(1).await;
        let (accounts, config) = accounts_with_cli(dir.path(), &server.base, RENEW);
        let slot = save(&accounts, "acct-ada", login("old", PAST));
        sign_in_cli(&config, "acct-ada", login("old", PAST));
        // Its chats hold the same tokens, and an MCP login of their own.
        let mut chats = login("old", PAST);
        chats["mcpOAuth"]["server"] = "chats".into();
        let chats = sign_in_chats(&accounts, &slot, "acct-ada", chats);
        let renewed = login("renewed", LATER);
        renews(dir.path(), &config.claude_creds_file(), &renewed);

        let row = &rows(&accounts.list(true).await.unwrap(), CLAUDE)[0];
        assert!(row.active);
        assert_eq!(row.usage_error, None);
        assert_eq!(used(row), [0.62, 0.35]);
        assert_eq!(*lock(&server.bearers), ["old", "renewed"]);
        // Zuse renews nothing itself.
        assert_eq!(*lock(&server.hits), ["GET /api/oauth/usage"; 2]);
        assert_eq!(saved(&accounts, "acct-ada"), renewed);
        let chats = read_json(&chats).unwrap();
        assert_eq!(chats["claudeAiOauth"], renewed["claudeAiOauth"]);
        assert_eq!(chats["mcpOAuth"]["server"], "chats");
    }

    #[tokio::test]
    async fn expired_chat_tokens_are_renewed_where_the_chats_are() {
        let dir = tempfile::tempdir().unwrap();
        let server = usage_server(1).await;
        let (accounts, _) = accounts_with_cli(dir.path(), &server.base, RENEW);
        let slot = save(&accounts, "acct-ada", login("dead", PAST));
        let chats = sign_in_chats(&accounts, &slot, "acct-ada", login("chat", PAST + 1));
        renews(dir.path(), &chats, &login("renewed", LATER));

        let row = &rows(&accounts.list(true).await.unwrap(), CLAUDE)[0];
        assert_eq!(row.usage_error, None);
        assert_eq!(*lock(&server.bearers), ["chat", "renewed"]);
        assert_eq!(*lock(&server.hits), ["GET /api/oauth/usage"; 2]);
        assert_eq!(saved(&accounts, "acct-ada"), slot.credentials);
    }

    /// Only a refusal starts the CLI, and only once.
    #[tokio::test]
    async fn what_the_provider_accepts_decides_whether_a_login_is_renewed() {
        for (expires_at, refused, asked, ran, error) in [
            // The CLI has stored 0 for good tokens.
            (0, 0, &["old"][..], 0, None),
            (0, 1, &["old", "renewed"], 1, None),
            (0, 2, &["old", "renewed"], 1, Some(EXPIRED)),
            // It would leave this one as it is.
            (LATER, 1, &["old"], 0, Some(EXPIRED)),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let server = usage_server(refused).await;
            let (accounts, config) = accounts_with_cli(dir.path(), &server.base, RENEW);
            sign_in_cli(&config, "acct-ada", login("old", expires_at));
            let renewed = login("renewed", LATER);
            renews(dir.path(), &config.claude_creds_file(), &renewed);

            let row = &rows(&accounts.list(true).await.unwrap(), CLAUDE)[0];
            assert_eq!(row.usage_error.as_deref(), error);
            assert_eq!(*lock(&server.bearers), asked);
            assert_eq!(runs(dir.path()), ran);
        }
    }

    #[tokio::test]
    async fn a_login_that_cannot_be_renewed_says_why() {
        for (online, cli, ran, error) in [
            (true, RENEW, 1, "Signed out — sign in again"),
            (true, "exit 1", 1, EXPIRED),
            // New tokens could get lost on their way here.
            (false, RENEW, 0, "Couldn't reach Anthropic — retrying in "),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let server = usage_server(1).await;
            let base = match online {
                true => server.base.as_str(),
                false => "http://127.0.0.1:1",
            };
            let (accounts, config) = accounts_with_cli(dir.path(), base, cli);
            sign_in_cli(&config, "acct-ada", login("old", PAST));
            renews(dir.path(), &config.claude_creds_file(), &signed_out());

            // The second list shows what the first one found.
            for force in [true, false] {
                let row = &rows(&accounts.list(force).await.unwrap(), CLAUDE)[0];
                assert!(row.active);
                let shown = row.usage_error.as_deref().unwrap();
                assert!(shown.starts_with(error), "{shown}");
            }
            assert_eq!(runs(dir.path()), ran);
            // Its chats may still be signed in.
            assert_eq!(saved(&accounts, "acct-ada"), login("old", PAST));
        }
    }
}

#[tokio::test]
async fn a_limit_a_chat_runs_into_fills_that_window_of_its_account() {
    let request = |options: serde_json::Value| -> zuse_protocol::RunRequest {
        serde_json::from_value(serde_json::json!({
            "prompt": "hello", "cwd": "/tmp", "sandbox": "workspace-write", "modelOptions": options,
        }))
        .unwrap()
    };
    let dir = tempfile::tempdir().unwrap();
    let server = usage_server(0).await;
    let (accounts, config) = accounts_with(dir.path(), mocked(&server.base));
    sign_in_cli(&config, "acct-live", login("live", LATER));
    let other = save(&accounts, "acct-other", login("other", LATER));
    let live = slot_id_for(CLAUDE, "acct-live");
    let before = accounts.list(true).await.unwrap();

    let default = || request(serde_json::json!({}));
    let account = zuse_providers::credentials::ACCOUNT_OPTION;
    let picked = |id: &str| request(serde_json::json!({ account: id }));
    let connection = zuse_providers::claude::CONNECTION_OPTION;
    let proxied = request(serde_json::json!({ connection: "proxy-0123" }));
    let reset = Some(now_ms() + 3_600_000);
    accounts.note_usage_limit(CLAUDE, &default(), Some("five_hour"), reset);
    accounts.note_usage_limit(CLAUDE, &picked(&other.id), Some("seven_day"), reset);
    for (harness, request, window, resets_at) in [
        (HarnessId::Codex, default(), Some("seven_day"), reset),
        (CLAUDE, proxied, Some("seven_day"), reset),
        (CLAUDE, picked("gone"), Some("seven_day"), reset),
        (CLAUDE, default(), None, reset),
        (CLAUDE, default(), Some("seven_day_opus"), reset),
        (CLAUDE, default(), Some("seven_day"), None),
        (CLAUDE, default(), Some("seven_day"), Some(PAST)),
    ] {
        accounts.note_usage_limit(harness, &request, window, resets_at);
    }

    let after = accounts.list(false).await.unwrap();
    let row = |snapshot: &AgentAccountsSnapshot, id: &str| {
        rows(snapshot, CLAUDE)
            .into_iter()
            .find(|row| row.id == id)
            .unwrap()
    };
    assert_eq!(used(&row(&after, &live)), [1.0, 0.35]);
    assert_eq!(used(&row(&after, &other.id)), [0.62, 1.0]);
    let filled = row(&after, &live).usage_windows[0].resets_at.unwrap();
    assert_eq!(Some(filled.timestamp_millis()), reset);
    // The window next to it is no newer than it was.
    assert_eq!(
        row(&after, &live).usage_fetched_at,
        row(&before, &live).usage_fetched_at
    );
}

#[test]
fn a_window_that_has_reset_is_not_shown() {
    let fetched = 1_800_000_000_000;
    let window = |label: &str, resets_at: Option<i64>| AgentUsageWindow {
        label: label.into(),
        used_fraction: 0.4,
        resets_at: resets_at.and_then(DateTime::from_timestamp_millis),
    };
    let entry = UsageEntry {
        usage: Some(UsageSnapshot {
            windows: vec![
                window("Session", Some(fetched + 3_600_000)),
                window("Week", Some(fetched + 90_000_000)),
                // Reported as already reset: nothing has been used yet.
                window("Unused", Some(fetched - 1)),
                window("Undated", None),
            ],
            plan_label: None,
        }),
        fetched_at: Some(fetched),
        ..Default::default()
    };
    let shown = |now: i64| -> Vec<String> {
        let windows = entry.live_windows(now);
        windows.into_iter().map(|window| window.label).collect()
    };
    assert_eq!(
        shown(fetched + 3_600_000),
        ["Session", "Week", "Unused", "Undated"]
    );
    assert_eq!(shown(fetched + 3_700_000), ["Week", "Unused", "Undated"]);
}

#[test]
fn a_click_checks_sooner_but_leaves_a_rate_limit_alone() {
    let now = 1_800_000_000_000;
    let due = |error: Option<ProbeError>, secs: i64, tokens: &str, manual: bool| {
        let mut entry = UsageEntry::default();
        entry.record(
            error.map_or(Ok(UsageSnapshot::default()), Err),
            "same".into(),
            false,
            now,
        );
        let plan = ProbePlan {
            credentials: tokens,
            manual,
            min_interval: match manual {
                true => MANUAL_MIN_INTERVAL,
                false => FORCED_MIN_INTERVAL,
            },
        };
        entry.probe_due(&plan, now + secs * 1000)
    };
    let limited = || {
        Some(ProbeError::RateLimited {
            retry_after_secs: Some(3600),
        })
    };
    let refused = || Some(ProbeError::Unauthorized { status: 401 });
    let broken = || Some(ProbeError::Schema);
    for (error, secs, tokens, manual, expected) in [
        // Nothing wrong: only how recent the last check was counts.
        (None, 10, "same", false, false),
        (None, 10, "same", true, true),
        (None, 4, "same", true, false),
        (None, 31, "same", false, true),
        (None, -60, "same", false, true),
        // A rate limit holds for whoever asks with the same tokens.
        (limited(), 60, "same", false, false),
        (limited(), 60, "same", true, false),
        (limited(), 60, "new", false, true),
        (limited(), 3601, "same", false, true),
        // Refused tokens: new ones, or a click.
        (refused(), 60, "same", false, false),
        (refused(), 60, "new", false, true),
        (refused(), 60, "same", true, true),
        // Anything else has nothing to do with the tokens.
        (broken(), 60, "new", false, false),
        (broken(), 60, "same", true, true),
    ] {
        assert_eq!(
            due(error.clone(), secs, tokens, manual),
            expected,
            "{error:?} after {secs}s, {tokens} tokens, manual {manual}"
        );
    }
}
