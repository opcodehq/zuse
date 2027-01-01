//! Grok / Devin / OpenCode / Pi / Hermes accounts against fake credential
//! stores in temp dirs, fake CLIs and a local mock of every provider
//! endpoint — never a real login, token or network call.

use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

pub(super) fn write(path: &Path, contents: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

/// A JWT whose payload is `claims` (unsigned — only claims are mined).
pub(super) fn jwt(claims: serde_json::Value) -> String {
    format!(
        "e30.{}.sig",
        BASE64_URL.encode(serde_json::to_vec(&claims).unwrap())
    )
}

fn chatgpt_access(email: &str, account_id: &str, plan: &str) -> String {
    jwt(serde_json::json!({
        "https://api.openai.com/auth": {
            "chatgpt_account_id": account_id,
            "chatgpt_plan_type": plan,
        },
        "https://api.openai.com/profile": { "email": email },
    }))
}

type Handler = dyn Fn(&str, &str, &str) -> (u16, String) + Send + Sync;

/// A local stand-in for provider endpoints: `handler(method, path+query,
/// body)` answers every request; `hits` records `"METHOD path"`, `bearers`
/// the tokens they came with.
pub(super) struct MockServer {
    pub base: String,
    pub hits: Arc<Mutex<Vec<String>>>,
    pub bearers: Arc<Mutex<Vec<String>>>,
    _task: tokio::task::JoinHandle<()>,
}

impl MockServer {
    pub async fn start(
        handler: impl Fn(&str, &str, &str) -> (u16, String) + Send + Sync + 'static,
    ) -> Self {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let hits: Arc<Mutex<Vec<String>>> = Arc::default();
        let bearers: Arc<Mutex<Vec<String>>> = Arc::default();
        let handler: Arc<Handler> = Arc::new(handler);
        let (task_hits, task_bearers) = (hits.clone(), bearers.clone());
        let task = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let handler = handler.clone();
                let (hits, bearers) = (task_hits.clone(), task_bearers.clone());
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut chunk = [0u8; 8192];
                    let (head_end, length) = loop {
                        let n = socket.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&chunk[..n]);
                        if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
                            let length = head
                                .lines()
                                .find_map(|l| l.strip_prefix("content-length:"))
                                .and_then(|v| v.trim().parse::<usize>().ok())
                                .unwrap_or(0);
                            break (end + 4, length);
                        }
                    };
                    while raw.len() < head_end + length {
                        let n = socket.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&chunk[..n]);
                    }
                    let head = String::from_utf8_lossy(&raw[..head_end]).to_string();
                    let body = String::from_utf8_lossy(&raw[head_end..]).to_string();
                    let mut first = head.lines().next().unwrap_or("").split_whitespace();
                    let method = first.next().unwrap_or("").to_string();
                    let path = first.next().unwrap_or("").to_string();
                    // A Zuse open on this computer asks each new server this.
                    if method == "HEAD" {
                        return;
                    }
                    lock(&hits).push(format!("{method} {path}"));
                    lock(&bearers).extend(head.lines().find_map(|line| {
                        let (name, value) = line.split_once(": Bearer ")?;
                        name.eq_ignore_ascii_case("authorization")
                            .then(|| value.to_string())
                    }));
                    let (status, reply) = handler(&method, &path, &body);
                    let response = http_response(
                        &format!("{status} X"),
                        &[("Content-Type", "application/json")],
                        &reply,
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        Self {
            base,
            hits,
            bearers,
            _task: task,
        }
    }
}

pub(super) fn accounts_with(
    root: &Path,
    endpoints: ProbeEndpoints,
) -> (AgentAccounts, AgentAccountsConfig) {
    let config = AgentAccountsConfig::isolated(root);
    (
        AgentAccounts::with_endpoints(config.clone(), endpoints, Default::default()),
        config,
    )
}

/// Endpoints that all point at `base` (a mock), with slot refresh allowed.
pub(super) fn mocked(base: &str) -> ProbeEndpoints {
    ProbeEndpoints {
        claude_usage: format!("{base}/api/oauth/usage"),
        claude_token: format!("{base}/v1/oauth/token"),
        claude_loopback_token: format!("{base}/v1/oauth/token"),
        claude_profile: format!("{base}/api/oauth/profile"),
        codex_usage: format!("{base}/backend-api/wham/usage"),
        grok_usage: format!("{base}/v1/billing?format=credits"),
        github_api: base.to_string(),
        github_login: base.to_string(),
        openai_auth: base.to_string(),
        openai_port: 0,
        nous_portal: base.to_string(),
        allow_slot_refresh: true,
        allow_loopback_http: true,
    }
}

pub(super) fn rows(snapshot: &AgentAccountsSnapshot, harness: HarnessId) -> Vec<AgentAccount> {
    snapshot
        .accounts
        .iter()
        .filter(|a| a.harness == harness)
        .cloned()
        .collect()
}

async fn settle(accounts: &AgentAccounts, login_id: &str) -> Vec<AgentLoginPoll> {
    let mut seen = Vec::new();
    for _ in 0..300 {
        let poll = accounts.poll_login(login_id).await.unwrap();
        let done = poll.status != AgentLoginStatus::Pending;
        seen.push(poll);
        if done {
            return seen;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("login never settled: {seen:?}");
}

/// A fake CLI under `dir/bin` (the isolated config uses `dir/<agent>` as
/// each agent's home).
#[cfg(unix)]
pub(super) fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join("bin").join(name);
    let source = path.with_extension("sh");
    write(&source, body);
    // Copied by another process: one a parallel test starts would inherit
    // this one's open file, and Linux doesn't run a file open for writing.
    let mut install = std::process::Command::new("install");
    let install = install.args(["-m", "755"]).args([&source, &path]);
    assert!(install.status().unwrap().success());
    path
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

// ── Grok ────────────────────────────────────────────────────────────────────

fn grok_auth(user: &str, email: &str, key: &str) -> serde_json::Value {
    serde_json::json!({
        "https://auth.x.ai::client-1": {
            "key": key,
            "auth_mode": "oidc",
            "refresh_token": format!("refresh-{user}"),
            "expires_at": "2030-01-01T00:00:00Z",
            "oidc_issuer": "https://auth.x.ai",
            "oidc_client_id": "client-1",
            "user_id": user,
            "email": email,
            "first_name": "Ada",
            "last_name": "L",
            "subscription_tier": "SUBSCRIPTION_TIER_SUPER_GROK_HEAVY",
        }
    })
}

/// Removing a per-provider agent's live login drops that store entry only:
/// other issuers (Grok), other providers' logins and API keys (OpenCode)
/// stay; Devin's key file goes.
#[tokio::test]
async fn forgetting_a_live_login_signs_out_only_that_login() {
    let tmp = tempfile::tempdir().unwrap();
    let (accounts, config) = accounts_with(tmp.path(), ProbeEndpoints::default());
    let grok_file = config.grok_home.join("auth.json");
    let mut grok = grok_auth("user-a", "a@x.ai", "key-a");
    grok.as_object_mut().unwrap().insert(
        "https://sso.corp.example::cli".into(),
        serde_json::json!({ "refresh_token": "keep-me" }),
    );
    write(&grok_file, &grok.to_string());
    write(
        &config.opencode_auth_file,
        &serde_json::json!({
            "openai": openai_entry("a@example.com", "acct-a"),
            "anthropic": { "type": "api", "key": "sk-ant-keep" },
        })
        .to_string(),
    );
    write(
        &config.devin_credentials_file,
        "windsurf_api_key = \"devin-key-1234\"\n",
    );
    let snapshot = accounts.list(false).await.unwrap();
    for harness in [HarnessId::Grok, HarnessId::Opencode, HarnessId::Devin] {
        let live = rows(&snapshot, harness);
        assert_eq!(live.len(), 1, "{harness:?}");
        assert!(live[0].active);
        let left = rows(
            &accounts.forget(harness, &live[0].id).await.unwrap(),
            harness,
        );
        assert!(left.is_empty(), "{harness:?}: {left:?}");
        assert!(accounts.read_slots(harness).is_empty(), "{harness:?}");
    }
    let grok: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&grok_file).unwrap()).unwrap();
    assert!(grok.get("https://auth.x.ai::client-1").is_none());
    assert_eq!(
        grok["https://sso.corp.example::cli"]["refresh_token"],
        "keep-me"
    );
    let opencode: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&config.opencode_auth_file).unwrap())
            .unwrap();
    assert!(opencode.get("openai").is_none());
    assert_eq!(opencode["anthropic"]["key"], "sk-ant-keep");
    assert!(!config.devin_credentials_file.exists());
    // Nothing comes back on the next list.
    let snapshot = accounts.list(false).await.unwrap();
    for harness in [HarnessId::Grok, HarnessId::Opencode, HarnessId::Devin] {
        assert!(rows(&snapshot, harness).is_empty(), "{harness:?}");
    }
}

/// Grok's `/v1/billing?format=credits` serializes proto3 JSON, omitting
/// zero-valued `creditUsagePercent` (and `productUsage`) when usage is 0%.
#[tokio::test]
async fn grok_usage_treats_omitted_proto3_zero_percent_as_zero_and_rejects_empty_config() {
    let reply = Arc::new(Mutex::new(String::new()));
    let server_reply = reply.clone();
    let server = MockServer::start(move |method, path, _| match (method, path) {
        ("GET", "/v1/billing?format=credits") => (200, lock(&server_reply).clone()),
        _ => (404, String::new()),
    })
    .await;

    // 1. Live unified-billing 0% payload (proto3 omits creditUsagePercent and productUsage).
    *lock(&reply) = serde_json::json!({
        "config": {
            "currentPeriod": {
                "type": "USAGE_PERIOD_TYPE_WEEKLY",
                "start": "2026-12-26T06:46:58.979706+00:00",
                "end": "2027-01-02T06:46:58.979706+00:00"
            },
            "onDemandCap": { "val": 0 },
            "onDemandUsed": { "val": 0 },
            "isUnifiedBillingUser": true,
            "prepaidBalance": { "val": 0 },
            "topUpMethod": "TOP_UP_METHOD_INLINE_PAYMENT_METHOD",
            "billingPeriodStart": "2026-12-26T06:46:58.979706+00:00",
            "billingPeriodEnd": "2027-01-02T06:46:58.979706+00:00"
        }
    })
    .to_string();
    let tmp = tempfile::tempdir().unwrap();
    let (accounts, config) = accounts_with(tmp.path(), mocked(&server.base));
    write(
        &config.grok_home.join("auth.json"),
        &grok_auth("user-a", "a@x.ai", "key-a").to_string(),
    );
    let row = &rows(&accounts.list(true).await.unwrap(), HarnessId::Grok)[0];
    assert_eq!(row.usage_error, None);
    assert_eq!(row.usage_windows.len(), 1);
    assert_eq!(row.usage_windows[0].label, "Week");
    assert_eq!(row.usage_windows[0].used_fraction, 0.0);
    assert_eq!(
        row.usage_windows[0].resets_at,
        Some(
            chrono::DateTime::parse_from_rfc3339("2027-01-02T06:46:58.979706+00:00")
                .unwrap()
                .with_timezone(&Utc)
        )
    );

    // 2. Non-zero creditUsagePercent, GrokBuild productUsage (with omitted 0% and non-zero),
    //    dollar-based monthlyLimit fallback, and truly unknown/empty shapes.
    let nonzero = serde_json::json!({
        "config": {
            "currentPeriod": {
                "type": "USAGE_PERIOD_TYPE_MONTHLY",
                "end": "2027-02-01T00:00:00Z"
            },
            "creditUsagePercent": 37.5
        }
    });
    let snap = usage::grok_usage_snapshot(&nonzero).expect("non-zero creditUsagePercent");
    assert_eq!(snap.windows[0].label, "Month");
    assert!((snap.windows[0].used_fraction - 0.375).abs() < 1e-6);

    let product_zero = serde_json::json!({
        "config": {
            "currentPeriod": { "type": "USAGE_PERIOD_TYPE_DAILY" },
            "productUsage": [{ "product": "GrokBuild" }],
            "creditUsagePercent": 60.0
        }
    });
    let snap = usage::grok_usage_snapshot(&product_zero).expect("omitted product usagePercent");
    assert_eq!(snap.windows[0].label, "Day");
    assert_eq!(snap.windows[0].used_fraction, 0.0);

    let dollar_limit = serde_json::json!({
        "config": {
            "monthlyLimit": { "val": 10000 },
            "used": { "val": 2500 },
            "billingPeriodEnd": "2027-02-01T00:00:00Z"
        }
    });
    let snap = usage::grok_usage_snapshot(&dollar_limit).expect("monthlyLimit fallback");
    assert_eq!(snap.windows[0].label, "Month");
    assert!((snap.windows[0].used_fraction - 0.25).abs() < 1e-6);

    let dollar_limit_omitted_used = serde_json::json!({
        "config": {
            "monthlyLimit": { "val": 10000 },
            "billingPeriodEnd": "2027-02-01T00:00:00Z"
        }
    });
    let snap = usage::grok_usage_snapshot(&dollar_limit_omitted_used)
        .expect("monthlyLimit with omitted used");
    assert_eq!(snap.windows[0].label, "Month");
    assert_eq!(snap.windows[0].used_fraction, 0.0);

    for bad in [
        serde_json::json!({}),
        serde_json::json!({ "config": {} }),
        serde_json::json!({ "config": { "currentPeriod": {} } }),
        serde_json::json!({ "config": { "currentPeriod": { "type": false } } }),
        serde_json::json!({ "config": { "currentPeriod": { "type": "UNKNOWN" } } }),
        serde_json::json!({ "config": { "monthlyLimit": { "val": 0 }, "used": { "val": 0 } } }),
        serde_json::json!({ "config": { "monthlyLimit": { "val": 10000 }, "used": { "val": "bad" } } }),
        serde_json::json!({ "config": { "monthlyLimit": { "val": 10000 }, "used": "bad" } }),
        serde_json::json!({ "config": { "creditUsagePercent": "bad", "currentPeriod": { "type": "USAGE_PERIOD_TYPE_WEEKLY" } } }),
    ] {
        assert!(
            usage::grok_usage_snapshot(&bad).is_none(),
            "expected schema error for {bad}"
        );
    }
}

// ── Devin ───────────────────────────────────────────────────────────────────

// ── OpenCode / Pi ───────────────────────────────────────────────────────────

fn openai_entry(email: &str, account: &str) -> serde_json::Value {
    serde_json::json!({
        "type": "oauth",
        "access": chatgpt_access(email, account, "plus"),
        "refresh": format!("refresh-{account}"),
        "expires": 1,
        "accountId": account,
    })
}

#[tokio::test]
async fn opencode_swaps_one_provider_entry_and_leaves_the_rest() {
    let tmp = tempfile::tempdir().unwrap();
    let (accounts, config) = accounts_with(tmp.path(), ProbeEndpoints::default());
    let file = &config.opencode_auth_file;
    let store = |openai: serde_json::Value| {
        serde_json::json!({
            "openai": openai,
            "anthropic": { "type": "api", "key": "sk-ant-keep" },
            "zen": { "type": "wellknown", "key": "k", "token": "t" },
        })
        .to_string()
    };
    write(file, &store(openai_entry("a@example.com", "acct-a")));
    let rows_a = rows(&accounts.list(false).await.unwrap(), HarnessId::Opencode);
    assert_eq!(rows_a.len(), 1, "API-key entries aren't accounts");
    assert_eq!(rows_a[0].provider.as_deref(), Some("openai"));
    assert_eq!(rows_a[0].plan_label.as_deref(), Some("ChatGPT Plus"));
    assert_eq!(rows_a[0].email.as_deref(), Some("a@example.com"));
    let a_id = rows_a[0].id.clone();

    write(file, &store(openai_entry("b@example.com", "acct-b")));
    assert_eq!(
        rows(&accounts.list(false).await.unwrap(), HarnessId::Opencode).len(),
        2
    );
    accounts.activate(HarnessId::Opencode, &a_id).await.unwrap();
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    assert_eq!(written["openai"]["accountId"], "acct-a");
    assert_eq!(
        written["anthropic"]["key"], "sk-ant-keep",
        "other providers untouched"
    );
    assert_eq!(written["zen"]["token"], "t");
    #[cfg(unix)]
    assert_eq!(mode(file), 0o600);

    // A store that no longer parses is never overwritten.
    write(file, "{ not json");
    let err = accounts
        .write_keyed_entry(
            HarnessId::Opencode,
            "openai",
            Some(&openai_entry("a@example.com", "acct-a")),
        )
        .unwrap_err();
    assert!(err.to_string().contains("could not be parsed"), "{err}");
    assert_eq!(std::fs::read_to_string(file).unwrap(), "{ not json");
}

/// A live login zuse can't identify (an opaque token whose profile call
/// failed) is never replaced by a new sign-in — it has no slot, so it would
/// be lost.
#[tokio::test]
async fn a_new_login_never_replaces_an_unidentified_live_one() {
    let user_calls = Arc::new(AtomicUsize::new(0));
    let calls = user_calls.clone();
    let server = MockServer::start(move |method, path, _| match (method, path) {
        ("POST", "/login/device/code") => (
            200,
            r#"{"device_code":"dc","user_code":"ABCD-1234","verification_uri":"https://github.com/login/device","interval":1}"#.into(),
        ),
        ("POST", "/login/oauth/access_token") => {
            (200, r#"{"access_token":"gho_new","token_type":"bearer"}"#.into())
        }
        // The live token's lookup fails; the new login's succeeds.
        ("GET", "/user") if calls.fetch_add(1, Ordering::SeqCst) == 0 => (401, String::new()),
        ("GET", "/user") => (200, r#"{"id":42,"login":"octo"}"#.into()),
        _ => (404, String::new()),
    })
    .await;
    let tmp = tempfile::tempdir().unwrap();
    let (accounts, config) = accounts_with(tmp.path(), mocked(&server.base));
    write(
        &config.opencode_auth_file,
        &serde_json::json!({ "github-copilot": {
            "type": "oauth", "access": "gho_old", "refresh": "gho_old", "expires": 0,
        }})
        .to_string(),
    );
    let before = rows(&accounts.list(false).await.unwrap(), HarnessId::Opencode);
    assert!(before[0].active && !before[0].switchable);

    let start = accounts
        .start_login_with(HarnessId::Opencode, Some("github-copilot"), None)
        .await
        .unwrap();
    let polls = settle(&accounts, &start.login_id).await;
    assert_eq!(
        polls.last().unwrap().status,
        AgentLoginStatus::Done,
        "{polls:?}"
    );
    let live: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&config.opencode_auth_file).unwrap())
            .unwrap();
    assert_eq!(
        live["github-copilot"]["refresh"], "gho_old",
        "live untouched"
    );
    let rows = rows(&accounts.list(false).await.unwrap(), HarnessId::Opencode);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(
        rows.iter()
            .any(|a| a.email.as_deref() == Some("octo") && !a.active && a.switchable)
    );
}

// ── Hermes ──────────────────────────────────────────────────────────────────

// ── output scanning + reasons ───────────────────────────────────────────────

// ── review hardening: grok entries, endpoints, the secret writer ────────────

#[tokio::test]
async fn untrusted_endpoints_in_credentials_are_never_sent_a_secret() {
    let server = MockServer::start(|_, _, _| (200, "{}".into())).await;
    let tmp = tempfile::tempdir().unwrap();
    // Production endpoints: a loopback url in a credential is NOT trusted.
    let (accounts, config) = accounts_with(tmp.path(), ProbeEndpoints::default());
    write(
        &config.devin_credentials_file,
        &format!(
            "windsurf_api_key = \"k\"\napi_server_url = \"{}\"\n",
            server.base
        ),
    );
    write(
        &config.opencode_auth_file,
        &serde_json::json!({ "github-copilot": {
            "type": "oauth", "access": "gho_x", "refresh": "gho_x", "expires": 0,
            "enterpriseUrl": "evil.example/steal?x=1",
        }})
        .to_string(),
    );
    let hermes = serde_json::json!({ "active_provider": "nous", "credential_pool": { "nous": [
        { "id": "n1", "label": "n@example.com", "auth_type": "oauth", "priority": 0,
          "access_token": "t", "portal_base_url": "https://portal.nousresearch.com.evil.example" },
    ]}});
    write(&config.hermes_home.join("auth.json"), &hermes.to_string());
    let snapshot = accounts.list(true).await.unwrap();
    let devin = rows(&snapshot, HarnessId::Devin);
    assert_eq!(
        devin[0].usage_error.as_deref(),
        Some("Usage skipped — this login names a server zuse doesn't recognize")
    );
    let hermes = rows(&snapshot, HarnessId::Hermes);
    assert_eq!(hermes[0].usage_error, devin[0].usage_error);
    // The Copilot login is identified locally (no request to the host its
    // file names): switchable, labelled by that host, usage skipped.
    let copilot = rows(&snapshot, HarnessId::Opencode);
    assert!(copilot[0].switchable && copilot[0].active);
    assert_eq!(
        copilot[0].email.as_deref(),
        Some("GitHub Enterprise account · evil.example")
    );
    assert_eq!(copilot[0].usage_error, devin[0].usage_error);
    assert_eq!(
        lock(&server.hits).len(),
        0,
        "no request reached the planted server"
    );
}

/// Throwaway sign-in homes hold whatever a CLI writes (fresh tokens, in
/// modes the CLI picks): the accounts root and every login home are 0700
/// before a CLI starts — an older, looser root included — and Devin's
/// recording browser's url file is 0600.
#[cfg(unix)]
#[test]
fn the_accounts_root_and_sign_in_homes_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let loosen = |path: &Path| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o775)).unwrap()
    };
    let tmp = tempfile::tempdir().unwrap();
    let config = AgentAccountsConfig::isolated(tmp.path());
    let root = config.root_dir();
    std::fs::create_dir_all(&root).unwrap();
    loosen(&root);
    let (accounts, _) = accounts_with(tmp.path(), ProbeEndpoints::default());
    assert_eq!(
        mode(&root),
        0o700,
        "an existing root is tightened at startup"
    );

    loosen(&root);
    let home = accounts.login_home("0123456789abcdef").unwrap();
    assert_eq!(mode(&root), 0o700, "tightened again before a sign-in");
    assert_eq!(mode(&home), 0o700);

    let devin = accounts.devin_login_dirs("fedcba9876543210").unwrap();
    for dir in [&devin.home, &devin.data, &devin.config, &devin.cache] {
        assert_eq!(mode(dir), 0o700, "{}", dir.display());
    }
    assert_eq!(mode(&devin.url_file), 0o600);
    assert_eq!(std::fs::read_to_string(&devin.url_file).unwrap(), "");

    // The recording browser appends to that file without loosening it, and
    // creates a missing one owner-only too.
    let browser = ensure_recording_browser(&root).unwrap();
    assert_eq!(mode(&browser), 0o755);
    let missing = devin.home.join("fresh-url");
    for file in [&devin.url_file, &missing] {
        // Not run by itself, for the reason in `script`.
        let status = std::process::Command::new("/bin/sh")
            .arg(&browser)
            .arg("https://app.devin.ai/auth/cli/continue")
            .env("ZUSE_LOGIN_URL_FILE", file)
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(mode(file), 0o600, "{}", file.display());
        assert_eq!(
            std::fs::read_to_string(file).unwrap(),
            "https://app.devin.ai/auth/cli/continue\n"
        );
    }

    // Slot dirs are owner-only too.
    let slots = accounts.slots_dir(HarnessId::Grok).unwrap();
    assert_eq!(mode(&slots), 0o700);
}

/// The secret writer: random exclusive temp file, 0600 before any byte,
/// renamed over the target (replacing a symlink rather than writing through
/// it), and nothing left behind.
#[cfg(unix)]
#[test]
fn secret_writes_are_exclusive_owner_only_and_never_follow_symlinks() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let target = dir.join("auth.json");
    std::fs::write(&target, "old").unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
    // The old predictable temp name, pre-planted by someone else.
    let planted = dir.join(format!("auth.tmp-{}", std::process::id()));
    std::fs::write(&planted, "planted").unwrap();
    std::fs::set_permissions(&planted, std::fs::Permissions::from_mode(0o666)).unwrap();
    write_file_atomic(&target, b"secret", true).unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "secret");
    assert_eq!(
        mode(&target),
        0o600,
        "narrowed even though the target was 0644"
    );
    assert_eq!(std::fs::read_to_string(&planted).unwrap(), "planted");
    // A symlink at the target is replaced, never written through.
    let victim = dir.join("victim");
    std::fs::write(&victim, "keep").unwrap();
    let link = dir.join("link.json");
    std::os::unix::fs::symlink(&victim, &link).unwrap();
    write_file_atomic(&link, b"secret", true).unwrap();
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep");
    assert!(
        !std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(mode(&link), 0o600);
    // No temp files survive a write.
    let names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");
    // Non-secret writes keep the target's mode.
    let config = dir.join("config.json");
    std::fs::write(&config, "{}").unwrap();
    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o640)).unwrap();
    write_file_atomic(&config, b"{\"a\":1}", false).unwrap();
    assert_eq!(mode(&config), 0o640);
}

/// A failing CLI's last words reach the dialog without the authorize url's
/// parameters, the device code or anything token-shaped.
#[cfg(unix)]
#[tokio::test]
async fn a_failed_sign_ins_output_is_redacted_before_the_ui_sees_it() {
    let tmp = tempfile::tempdir().unwrap();
    let (accounts, _) = accounts_with(tmp.path(), ProbeEndpoints::default());
    let cli = script(
        tmp.path(),
        "grok",
        "#!/bin/sh\necho 'failed at https://auth.x.ai/device?user_code=WXYZ-9876&state=s3cr3t with code WXYZ-9876 token=eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.sig' >&2\nexit 2\n",
    );
    accounts.override_cli(HarnessId::Grok, cli);
    let start = accounts.start_login(HarnessId::Grok).await.unwrap();
    let polls = settle(&accounts, &start.login_id).await;
    let message = polls.last().unwrap().message.clone().unwrap();
    assert_eq!(
        message,
        "failed at https://auth.x.ai/device?… with code [code] token=[redacted]"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn antigravity_captures_the_browser_even_when_the_agent_prints_no_url() {
    let tmp = tempfile::tempdir().unwrap();
    let accounts = AgentAccounts::new(AgentAccountsConfig::isolated(tmp.path()));
    let agent = script(
        tmp.path(),
        "fake-acp",
        r#"#!/bin/sh
set -eu
while IFS= read -r line; do
    id=$(echo "$line" | sed 's/.*"id":\([0-9]*\).*/\1/')
    case "$line" in
        *initialize*) echo "{\"id\":$id,\"result\":{\"protocolVersion\":1,\"authMethods\":[{\"id\":\"oauth-personal\"}]}}" ;;
        *authenticate*)
            xdg-open 'http://127.0.0.1:4567/onboarding?login=true'
            sleep 1
            dir="$(dirname "$0")/../gemini/antigravity-acp"
            mkdir -p "$dir"
            echo '{}' > "$dir/antigravity-oauth-token"
            echo "{\"id\":$id,\"result\":{}}" ;;
    esac
done
"#,
    );
    accounts.override_cli(HarnessId::Antigravity, agent);
    let start = accounts.start_login(HarnessId::Antigravity).await.unwrap();
    let polls = settle(&accounts, &start.login_id).await;
    let url = polls
        .iter()
        .find_map(|p| p.url.as_deref())
        .expect("Zuse sign-in page");
    assert!(url.contains("/zuse/antigravity/"));
    assert_eq!(polls.last().unwrap().status, AgentLoginStatus::Done);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn antigravity_linux_google_login_skips_desktop_onboarding() {
    let tmp = tempfile::tempdir().unwrap();
    let accounts = AgentAccounts::new(AgentAccountsConfig::isolated(tmp.path()));
    let cli = script(
        tmp.path(),
        "agy",
        r#"#!/bin/sh
set -eu
case "$*" in
  "login --help") echo '--status' ;;
  login)
    xdg-open 'https://accounts.google.com/o/oauth2/auth?redirect_uri=http%3A%2F%2Flocalhost%3A39451%2Fauth%2Fcallback'
    sleep 1
    mkdir -p "$GEMINI_HOME/antigravity-cli"
    echo '{}' > "$GEMINI_HOME/antigravity-cli/antigravity-oauth-token" ;;
  *) exit 1 ;;
esac
"#,
    );
    accounts.override_cli(HarnessId::Antigravity, cli);
    let start = accounts.start_login(HarnessId::Antigravity).await.unwrap();
    let polls = settle(&accounts, &start.login_id).await;
    assert_eq!(polls.last().unwrap().status, AgentLoginStatus::Done);
    let url = polls.iter().find_map(|p| p.url.as_deref()).unwrap();
    let body = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(url)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(body.contains("https://accounts.google.com/o/oauth2/auth?"));
    assert!(!body.contains("/onboarding"));
    assert!(accounts.login_status().await[&HarnessId::Antigravity]);
}
