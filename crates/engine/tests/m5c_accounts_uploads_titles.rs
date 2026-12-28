//! M5c integration: agent-account slot mechanics (claude-swap), uploads
//! chunk→commit→readback + path jail, chat auto-titling with the mock harness,
//! and the RPC dispatch for each new method over the memory transport.
//!
//! Account tests use explicit `AgentAccountsConfig` paths under a tempdir (never
//! the real `~/.claude` / `~/.codex`), so they are hermetic and parallel-safe.

use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64_URL;
use sha2::{Digest as _, Sha256};

use zuse_engine::{AgentAccounts, AgentAccountsConfig, Repos, worktree_branch_from_title};
use zuse_protocol::{AgentAccountsSnapshot, HarnessId};

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// AgentAccounts wired to temp claude/codex homes.
fn test_accounts(root: &Path) -> (AgentAccounts, AgentAccountsConfig) {
    let config = AgentAccountsConfig {
        data_dir: root.join("data"),
        claude_config_dir: root.join("claude"),
        claude_config_file: root.join("claude.json"),
        codex_home: root.join("codex"),
        cursor_sdk_auth_file: root.join("cursor-sdk").join("auth.json"),
        // File-only: a temp config must never reach the real Keychain login.
        claude_keychain_service: None,
        antigravity_home: Some(root.join("gemini")),
        antigravity_keychain: false,
        // Grok / Devin / OpenCode / Pi / Hermes: temp homes too.
        ..AgentAccountsConfig::isolated(root)
    };
    (AgentAccounts::new(config.clone()), config)
}

fn write_claude_login(config: &AgentAccountsConfig, email: &str, uuid: &str, token: &str) {
    std::fs::create_dir_all(&config.claude_config_dir).expect("claude dir");
    std::fs::write(
        &config.claude_config_file,
        serde_json::json!({
            "oauthAccount": {
                "accountUuid": uuid,
                "emailAddress": email,
                "displayName": "Test User",
                "organizationName": "Test Org",
                "organizationType": "claude_max",
                "organizationRateLimitTier": "default_claude_max_20x",
            },
            "userID": format!("user-{uuid}"),
            "projects": { "/keep/me": { "history": [] } },
        })
        .to_string(),
    )
    .expect("claude config");
    std::fs::write(
        config.claude_config_dir.join(".credentials.json"),
        serde_json::json!({
            "claudeAiOauth": {
                "accessToken": token,
                "refreshToken": format!("refresh-{token}"),
                // Far-future expiry: usage probes must never try to rotate it.
                "expiresAt": 4_102_444_800_000i64,
            }
        })
        .to_string(),
    )
    .expect("claude creds");
}

fn fake_team_id_token(email: &str, user_id: &str, workspace_id: &str) -> String {
    let header = BASE64_URL.encode(br#"{"alg":"none"}"#);
    let payload = BASE64_URL.encode(
        serde_json::json!({
            "email": email,
            "name": "Codex Team User",
            "https://api.openai.com/auth": {
                "chatgpt_account_id": workspace_id,
                "chatgpt_user_id": user_id,
                "chatgpt_plan_type": "team",
            },
        })
        .to_string(),
    );
    format!("{header}.{payload}.x")
}

fn write_codex_team_login(
    config: &AgentAccountsConfig,
    email: &str,
    user_id: &str,
    workspace_id: &str,
) {
    std::fs::create_dir_all(&config.codex_home).expect("codex home");
    std::fs::write(
        config.codex_home.join("auth.json"),
        serde_json::json!({
            "tokens": {
                "id_token": fake_team_id_token(email, user_id, workspace_id),
                "access_token": format!("at-{user_id}"),
                "account_id": workspace_id,
            }
        })
        .to_string(),
    )
    .expect("codex team auth");
}

fn account_emails(snapshot: &AgentAccountsSnapshot, harness: HarnessId) -> Vec<(String, bool)> {
    snapshot
        .accounts
        .iter()
        .filter(|a| a.harness == harness)
        .map(|a| (a.email.clone().unwrap_or_default(), a.active))
        .collect()
}

async fn git(cwd: &Path, args: &[&str]) {
    let output = tokio::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@test")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@test")
        .output()
        .await
        .expect("git spawns");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

async fn init_repo(dir: &Path) {
    std::fs::create_dir_all(dir).expect("repo dir");
    git(dir, &["init", "-b", "main"]).await;
    std::fs::write(dir.join("a.txt"), "one\n").expect("write a.txt");
    git(dir, &["add", "."]).await;
    git(dir, &["commit", "-m", "initial"]).await;
}

// ---------------------------------------------------------------------------
// Agent accounts — claude slot swap round trip
// ---------------------------------------------------------------------------

#[tokio::test]
async fn claude_slot_swap_round_trip() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (accounts, config) = test_accounts(tmp.path());

    // Live login = Alice. Listing detects + auto-snapshots her into a slot.
    write_claude_login(&config, "alice@example.com", "uuid-alice", "token-alice");
    let snapshot = accounts.list(false).await.expect("list");
    assert_eq!(
        account_emails(&snapshot, HarnessId::ClaudeCode),
        vec![("alice@example.com".to_string(), true)]
    );
    let alice = &snapshot.accounts[0];
    assert_eq!(
        alice.plan_label.as_deref(),
        Some("Max 20×"),
        "plan label parse"
    );
    assert_eq!(alice.display_name.as_deref(), Some("Test User"));
    assert_eq!(alice.organization.as_deref(), Some("Test Org"));
    assert!(alice.switchable);
    assert!(snapshot.warnings.is_empty());
    let alice_id = alice.id.clone();
    assert_eq!(alice_id.len(), 16, "slot id is 16 hex chars");

    // Bob logs in via the CLI (live files replaced) — next list snapshots Bob
    // and shows Alice as a saved, inactive slot.
    write_claude_login(&config, "bob@example.com", "uuid-bob", "token-bob");
    let snapshot = accounts.list(false).await.expect("list bob");
    let mut emails = account_emails(&snapshot, HarnessId::ClaudeCode);
    emails.sort();
    assert_eq!(
        emails,
        vec![
            ("alice@example.com".to_string(), false),
            ("bob@example.com".to_string(), true)
        ]
    );

    // Activate Alice: her slot's tokens land in the live files, Bob's live
    // session is auto-snapshotted first, identity merged into claude.json.
    let snapshot = accounts
        .activate(HarnessId::ClaudeCode, &alice_id)
        .await
        .expect("activate");
    let mut emails = account_emails(&snapshot, HarnessId::ClaudeCode);
    emails.sort();
    assert_eq!(
        emails,
        vec![
            ("alice@example.com".to_string(), true),
            ("bob@example.com".to_string(), false)
        ]
    );
    let creds: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(config.claude_config_dir.join(".credentials.json"))
            .expect("creds readable"),
    )
    .expect("creds json");
    assert_eq!(creds["claudeAiOauth"]["accessToken"], "token-alice");
    let cfg: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&config.claude_config_file).expect("cfg"))
            .expect("cfg json");
    assert_eq!(cfg["oauthAccount"]["emailAddress"], "alice@example.com");
    assert_eq!(cfg["userID"], "user-uuid-alice");
    // The rest of the config survived the merge (only identity fields swapped).
    assert!(
        cfg["projects"]["/keep/me"].is_object(),
        "unrelated config keys preserved"
    );

    // Slot files: exactly two, under data/agent-accounts/claude-code.
    let slots_dir = config.data_dir.join("agent-accounts").join("claude-code");
    let slot_count = std::fs::read_dir(&slots_dir)
        .expect("slots dir")
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .count();
    assert_eq!(slot_count, 2);

    // Corrupt claude.json → activate must refuse rather than wipe it.
    std::fs::write(&config.claude_config_file, "{ definitely not json").expect("corrupt");
    let bob_id = snapshot
        .accounts
        .iter()
        .find(|a| a.email.as_deref() == Some("bob@example.com"))
        .expect("bob listed")
        .id
        .clone();
    let refused = accounts.activate(HarnessId::ClaudeCode, &bob_id).await;
    assert!(refused.is_err(), "parse-failed config must block the swap");
    assert_eq!(
        std::fs::read_to_string(&config.claude_config_file).expect("still there"),
        "{ definitely not json",
        "the unparsable config was left untouched"
    );
}

#[tokio::test]
async fn claude_account_switch_keeps_live_mcp_oauth() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (accounts, config) = test_accounts(tmp.path());
    let creds_file = config.claude_config_dir.join(".credentials.json");

    write_claude_login(&config, "alice@example.com", "uuid-alice", "token-alice");
    // Alice's first snapshot includes a MCP token that will go stale.
    std::fs::write(
        &creds_file,
        serde_json::json!({
            "claudeAiOauth": {
                "accessToken": "token-alice",
                "refreshToken": "refresh-token-alice",
                "expiresAt": 4_102_444_800_000i64,
            },
            "mcpOAuth": { "github": { "accessToken": "stale-github" } },
            "pluginSecrets": { "old": true },
            "trustedDeviceToken": "alice-device",
        })
        .to_string(),
    )
    .expect("alice mcp creds");
    let snapshot = accounts.list(false).await.expect("list alice");
    let alice_id = snapshot
        .accounts
        .iter()
        .find(|a| a.email.as_deref() == Some("alice@example.com"))
        .expect("alice listed")
        .id
        .clone();

    // Bob becomes live; MCP tokens rotate while he is the active login.
    write_claude_login(&config, "bob@example.com", "uuid-bob", "token-bob");
    std::fs::write(
        &creds_file,
        serde_json::json!({
            "claudeAiOauth": {
                "accessToken": "token-bob",
                "refreshToken": "refresh-token-bob",
                "expiresAt": 4_102_444_800_000i64,
            },
            "mcpOAuth": { "github": { "accessToken": "live-github" } },
            "pluginSecrets": { "live": true },
            "trustedDeviceToken": "bob-device",
        })
        .to_string(),
    )
    .expect("bob mcp creds");
    accounts.list(false).await.expect("list bob");

    accounts
        .activate(HarnessId::ClaudeCode, &alice_id)
        .await
        .expect("activate alice");

    let creds: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&creds_file).expect("creds readable"))
            .expect("creds json");
    assert_eq!(creds["claudeAiOauth"]["accessToken"], "token-alice");
    assert_eq!(
        creds["trustedDeviceToken"], "alice-device",
        "account-bound device token stays with the slot"
    );
    assert_eq!(
        creds["mcpOAuth"]["github"]["accessToken"], "live-github",
        "live MCP OAuth must survive the switch, not Alice's stale snapshot"
    );
    assert_eq!(creds["pluginSecrets"]["live"], true);
    assert!(
        creds["pluginSecrets"].get("old").is_none(),
        "slot plugin secrets must not clobber the live generation"
    );
}

#[tokio::test]
async fn codex_team_seats_are_distinct_and_legacy_slots_are_migrated() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (accounts, config) = test_accounts(tmp.path());
    write_codex_team_login(&config, "erin@team.com", "user-erin", "ws-team");
    let snapshot = accounts.list(false).await.expect("list erin");
    let erin_id = snapshot
        .accounts
        .iter()
        .find(|a| a.email.as_deref() == Some("erin@team.com"))
        .expect("erin")
        .id
        .clone();

    // Simulate the workspace-only slot format written by older versions.
    let slots = config.data_dir.join("agent-accounts").join("codex");
    let mut legacy: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(slots.join(format!("{erin_id}.json"))).expect("erin slot"),
    )
    .expect("slot json");
    let digest = Sha256::digest(b"codex:ws-team");
    let legacy_id = digest[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    legacy["id"] = serde_json::json!(legacy_id);
    legacy["accountKey"] = serde_json::json!("ws-team");
    std::fs::write(slots.join(format!("{legacy_id}.json")), legacy.to_string())
        .expect("legacy slot");
    std::fs::remove_file(slots.join(format!("{erin_id}.json"))).expect("remove new slot");

    // Another teammate in the same workspace must get a separate slot, and
    // migration must preserve Erin's credentials under her stable new id.
    write_codex_team_login(&config, "finn@team.com", "user-finn", "ws-team");
    let snapshot = accounts.list(false).await.expect("list finn");
    let mut emails = account_emails(&snapshot, HarnessId::Codex);
    emails.sort();
    assert_eq!(
        emails,
        vec![
            ("erin@team.com".to_string(), false),
            ("finn@team.com".to_string(), true),
        ]
    );
    assert!(!slots.join(format!("{legacy_id}.json")).exists());
    assert!(slots.join(format!("{erin_id}.json")).exists());
}

#[tokio::test]
async fn forget_guards_and_removes_slots() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (accounts, config) = test_accounts(tmp.path());
    write_claude_login(&config, "alice@example.com", "uuid-alice", "token-alice");
    let snapshot = accounts.list(false).await.expect("list");
    let alice_id = snapshot.accounts[0].id.clone();

    // Path-shaped ids never reach the filesystem.
    assert!(
        accounts
            .forget(HarnessId::ClaudeCode, "../../evil")
            .await
            .is_err()
    );
    assert!(
        accounts
            .forget(HarnessId::ClaudeCode, "ABCDEF0123456789")
            .await
            .is_err()
    );
    // A non-active slot forgets cleanly.
    write_claude_login(&config, "bob@example.com", "uuid-bob", "token-bob");
    accounts.list(false).await.expect("list bob");
    let snapshot = accounts
        .forget(HarnessId::ClaudeCode, &alice_id)
        .await
        .expect("forget alice");
    assert_eq!(
        account_emails(&snapshot, HarnessId::ClaudeCode),
        vec![("bob@example.com".to_string(), true)]
    );

    // The live (and only) login forgets too — by signing the CLI out, so it
    // isn't re-detected; the rest of ~/.claude.json survives.
    let bob_id = snapshot.accounts[0].id.clone();
    let snapshot = accounts
        .forget(HarnessId::ClaudeCode, &bob_id)
        .await
        .expect("forget live bob");
    assert!(account_emails(&snapshot, HarnessId::ClaudeCode).is_empty());
    let cfg: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&config.claude_config_file).unwrap())
            .unwrap();
    assert!(cfg.get("oauthAccount").is_none());
    assert!(cfg["projects"].get("/keep/me").is_some());
    let creds: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(config.claude_config_dir.join(".credentials.json")).unwrap(),
    )
    .unwrap();
    assert!(creds.get("claudeAiOauth").is_none());
}

/// Grok, Devin, OpenCode and Pi through the public API: each live login is
/// snapshotted, a second login is kept beside it, and switching rewrites
/// exactly that agent's store (for OpenCode/Pi: exactly that provider's
/// entry) at 0600.
#[tokio::test]
async fn grok_devin_opencode_and_pi_logins_swap_round_trip() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (accounts, config) = test_accounts(tmp.path());
    let write = |path: &Path, contents: String| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    };
    let grok = |user: &str| {
        serde_json::json!({ "https://auth.x.ai::c": {
            "key": format!("key-{user}"), "refresh_token": "r", "oidc_issuer": "https://auth.x.ai",
            "oidc_client_id": "c", "user_id": user, "email": format!("{user}@x.ai"),
        }})
        .to_string()
    };
    let devin = |key: &str| format!("windsurf_api_key = \"{key}\"\n");
    let chatgpt = |account: &str| {
        let claims = serde_json::json!({
            "https://api.openai.com/auth": { "chatgpt_account_id": account, "chatgpt_plan_type": "plus" },
            "https://api.openai.com/profile": { "email": format!("{account}@example.com") },
        });
        serde_json::json!({
            "type": "oauth",
            "access": format!("e30.{}.sig", BASE64_URL.encode(claims.to_string())),
            "refresh": format!("refresh-{account}"),
            "expires": 1,
            "accountId": account,
        })
    };
    let grok_file = config.grok_home.join("auth.json");
    let opencode_file = config.opencode_auth_file.clone();
    let pi_file = config.pi_agent_dir.join("auth.json");
    let opencode = |account: &str| {
        serde_json::json!({ "openai": chatgpt(account), "openrouter": { "type": "api", "key": "keep" } })
            .to_string()
    };
    let pi = |account: &str| serde_json::json!({ "openai-codex": chatgpt(account) }).to_string();

    write(&grok_file, grok("ann"));
    write(&config.devin_credentials_file, devin("devin-ann"));
    write(&opencode_file, opencode("ann"));
    write(&pi_file, pi("ann"));
    let first = accounts.list(false).await.expect("list");
    let id_of = |snapshot: &AgentAccountsSnapshot, harness| {
        snapshot
            .accounts
            .iter()
            .find(|a| a.harness == harness && a.active)
            .map(|a| a.id.clone())
            .expect("live login listed")
    };
    let ann: Vec<(HarnessId, String)> = [
        HarnessId::Grok,
        HarnessId::Devin,
        HarnessId::Opencode,
        HarnessId::Pi,
    ]
    .into_iter()
    .map(|h| (h, id_of(&first, h)))
    .collect();

    write(&grok_file, grok("bob"));
    write(&config.devin_credentials_file, devin("devin-bob"));
    write(&opencode_file, opencode("bob"));
    write(&pi_file, pi("bob"));
    let second = accounts.list(false).await.expect("list");
    for (harness, _) in &ann {
        let rows: Vec<_> = second
            .accounts
            .iter()
            .filter(|a| a.harness == *harness)
            .collect();
        assert_eq!(rows.len(), 2, "{harness:?} keeps both logins");
        assert_eq!(rows.iter().filter(|a| a.active).count(), 1);
        assert!(rows.iter().all(|a| a.switchable));
    }
    for (harness, id) in &ann {
        let snapshot = accounts.activate(*harness, id).await.expect("switch");
        assert!(snapshot.accounts.iter().any(|a| a.id == *id && a.active));
    }
    assert!(
        std::fs::read_to_string(&grok_file)
            .unwrap()
            .contains("key-ann")
    );
    assert!(
        std::fs::read_to_string(&config.devin_credentials_file)
            .unwrap()
            .contains("devin-ann")
    );
    let opencode_live: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&opencode_file).unwrap()).unwrap();
    assert_eq!(opencode_live["openai"]["accountId"], "ann");
    assert_eq!(opencode_live["openrouter"]["key"], "keep");
    let pi_live: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&pi_file).unwrap()).unwrap();
    assert_eq!(pi_live["openai-codex"]["accountId"], "ann");
    #[cfg(unix)]
    for file in [
        &grok_file,
        &config.devin_credentials_file,
        &opencode_file,
        &pi_file,
    ] {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{}", file.display());
    }
    // OpenCode / Pi rows name the provider they belong to.
    let snapshot = accounts.list(false).await.expect("list");
    assert!(
        snapshot
            .accounts
            .iter()
            .filter(|a| matches!(a.harness, HarnessId::Opencode | HarnessId::Pi))
            .all(|a| a.provider.is_some())
    );
}

// ---------------------------------------------------------------------------
// Uploads
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Titling
// ---------------------------------------------------------------------------

#[tokio::test]
async fn worktree_branches_follow_the_chosen_prefix() {
    use zuse_protocol::pull_request_settings::GitDefaults;
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo_dir = tmp.path().join("repo");
    init_repo(&repo_dir).await;
    let repos = Repos::with_worktrees_root(
        &tmp.path().join("data"),
        "device-test",
        tmp.path().join("worktrees"),
    );
    for (prefix, start) in [("team/ada", "team/ada/"), ("", "")] {
        repos
            .set_git_defaults(GitDefaults {
                branch_prefix: prefix.into(),
                ..Default::default()
            })
            .unwrap();
        let wt = repos
            .create_worktree(&repo_dir, "main")
            .await
            .expect("worktree");
        assert_eq!(wt.branch, format!("{start}{}", wt.name));
        let path = Path::new(&wt.path);
        let title = format!("Fix Login {}", prefix.len());
        let named = format!("{start}fix-login-{}", prefix.len());
        let renamed = repos
            .rename_worktree_branch(path, &wt.branch, &title)
            .await
            .expect("renamed");
        assert_eq!(renamed, named);
        assert_eq!(
            repos
                .rename_worktree_branch(path, &named, "Another title")
                .await
                .expect("kept"),
            named
        );
        // Deleted with its worktree, as `zuse/` branches are.
        repos.delete_worktree(&repo_dir, path).await.unwrap();
        assert!(!has_branch(&repo_dir, &named));
    }
    // The user's own branch survives, even under the chosen prefix.
    let wt = repos.create_worktree(&repo_dir, "main").await.unwrap();
    let path = Path::new(&wt.path);
    let switched = std::process::Command::new("git")
        .args(["switch", "-qc", "ada-work"])
        .current_dir(path)
        .status()
        .unwrap();
    assert!(switched.success());
    repos.delete_worktree(&repo_dir, path).await.unwrap();
    assert!(has_branch(&repo_dir, "ada-work"));
    // So does a branch Zuse made for another worktree.
    let first = repos.create_worktree(&repo_dir, "main").await.unwrap();
    let second = repos.create_worktree(&repo_dir, "main").await.unwrap();
    for (path, args) in [
        (&first.path, ["switch", "-q", "--detach"]),
        (&second.path, ["switch", "-q", first.branch.as_str()]),
    ] {
        let moved = std::process::Command::new("git")
            .args(args)
            .current_dir(path)
            .status()
            .unwrap();
        assert!(moved.success());
    }
    repos
        .delete_worktree(&repo_dir, Path::new(&second.path))
        .await
        .unwrap();
    assert!(has_branch(&repo_dir, &first.branch));
}

fn has_branch(repo: &Path, branch: &str) -> bool {
    std::process::Command::new("git")
        .args(["rev-parse", "-q", "--verify"])
        .arg(format!("refs/heads/{branch}"))
        .current_dir(repo)
        .output()
        .unwrap()
        .status
        .success()
}

#[tokio::test]
async fn rename_worktree_branch_guards_and_collisions() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo_dir = tmp.path().join("repo");
    init_repo(&repo_dir).await;
    let repos = Repos::with_worktrees_root(
        &tmp.path().join("data"),
        "device-test",
        tmp.path().join("worktrees"),
    );
    let wt = repos
        .create_worktree(&repo_dir, "main")
        .await
        .expect("worktree");
    let wt_path = Path::new(&wt.path);

    // Guard: expected branch mismatch → no-op, returns the actual branch.
    let unchanged = repos
        .rename_worktree_branch(wt_path, "zuse/not-this-one", "Some Title")
        .await
        .expect("guarded");
    assert_eq!(unchanged, wt.branch);

    // Happy path: renamed to the title slug.
    let renamed = repos
        .rename_worktree_branch(wt_path, &wt.branch, "Add Dark Mode!")
        .await
        .expect("renamed");
    assert_eq!(renamed, "zuse/add-dark-mode");

    // Already renamed → the guard (branch no longer zuse/<folder>) makes any
    // further title rename a no-op.
    let again = repos
        .rename_worktree_branch(wt_path, "zuse/add-dark-mode", "Different Title")
        .await
        .expect("second rename");
    assert_eq!(again, "zuse/add-dark-mode");

    // Collision: a second worktree whose title slug already exists gets the
    // stable hash suffix.
    let wt2 = repos
        .create_worktree(&repo_dir, "main")
        .await
        .expect("worktree 2");
    let renamed2 = repos
        .rename_worktree_branch(Path::new(&wt2.path), &wt2.branch, "Add Dark Mode!")
        .await
        .expect("suffixed rename");
    assert!(
        renamed2.starts_with("zuse/add-dark-mode-")
            && renamed2.len() == "zuse/add-dark-mode-".len() + 6,
        "suffixed: {renamed2}"
    );

    // Slug edge cases.
    assert_eq!(
        worktree_branch_from_title("  Fix `Login` Flow!  "),
        "zuse/fix-login-flow"
    );
    assert_eq!(worktree_branch_from_title("***"), "zuse/update");
    assert_eq!(
        worktree_branch_from_title("Cafe's Dark Mode"),
        "zuse/cafes-dark-mode"
    );
}

// ---------------------------------------------------------------------------
// RPC dispatch
// ---------------------------------------------------------------------------
