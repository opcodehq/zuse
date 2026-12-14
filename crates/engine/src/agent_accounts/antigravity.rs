//! Zuse owns the local browser tab. Antigravity owns Google consent and
//! token exchange. No authorization code passes through the status page.
use super::*;
use axum::{Router, http::StatusCode, response::Html, routing::get};
use tokio::sync::watch;
use zuse_browser_page as page;
use zuse_providers::acp::{SignInOptions, SignInProgress};

fn provider_url(raw: &str) -> bool {
    stores::trusted_page(raw, &["accounts.google.com", "antigravity.google"])
        || reqwest::Url::parse(raw).is_ok_and(|url| {
            url.scheme() == "http"
                && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
                && url.username().is_empty()
                && url.password().is_none()
                && url.port().is_some_and(|p| p >= 1024)
                && url.path() == "/onboarding"
        })
}

// The Linux CLI uses a localhost callback and the shared Google keyring.
// ACP onboarding can try to reopen the separate Antigravity desktop app.
#[cfg(target_os = "linux")]
async fn linux_login_program(acp: &zuse_providers::AcpHarness, home: &Path) -> Option<PathBuf> {
    if zuse_providers::acp::antigravity_saved_auth_method(home)
        .is_some_and(|m| m != "oauth-personal")
    {
        return None;
    }
    let cli = acp.launch_program().ok()?;
    if !zuse_providers::acp::is_antigravity_cli_binary(&cli) {
        return None;
    }
    // Older releases only support ACP authentication.
    let help = tokio::time::timeout(
        Duration::from_secs(4),
        tokio::process::Command::new(&cli)
            .args(["login", "--help"])
            .env("GEMINI_HOME", home)
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    (help.status.success()
        && [help.stdout, help.stderr]
            .iter()
            .any(|s| String::from_utf8_lossy(s).contains("--status")))
    .then_some(cli)
}

#[cfg(target_os = "linux")]
async fn linux_login(cli: PathBuf, home: &Path, options: SignInOptions) -> Result<(), String> {
    use std::process::Stdio;
    let mut cmd = tokio::process::Command::new(cli);
    cmd.arg("login")
        .env("GEMINI_HOME", home)
        .envs(options.env)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if let Some(browser) = options.browser {
        cmd.env("BROWSER", browser);
    }
    let status = tokio::time::timeout(Duration::from_secs(300), cmd.status())
        .await
        .map_err(|_| "Google sign-in timed out. Start again in Zuse.")?
        .map_err(|e| format!("Could not start Antigravity sign-in: {e}"))?;
    if !status.success() {
        return Err("Google sign-in didn’t finish. Try again in Zuse.".into());
    }
    Ok(())
}

pub(super) async fn sign_in(
    acp: zuse_providers::AcpHarness,
    config: AgentAccountsConfig,
    state: Arc<Mutex<TaskLoginState>>,
) {
    let (tx, rx) = watch::channel(None);
    let result = run(acp, &config, &state, rx).await;
    let _ = tx.send(Some(result.is_ok()));
    lock(&state).outcome = Some(result);
}

async fn run(
    acp: zuse_providers::AcpHarness,
    config: &AgentAccountsConfig,
    state: &Mutex<TaskLoginState>,
    rx_status: watch::Receiver<Option<bool>>,
) -> Result<(), String> {
    let mut options = SignInOptions {
        url_filter: Some(provider_url),
        ..Default::default()
    };
    let dir = tempfile::tempdir_in(config.private_root().map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let file = dir.path().join("url");
    #[cfg(unix)]
    {
        let browser =
            ensure_recording_browser(dir.path()).ok_or("Could not prepare the sign-in browser.")?;
        options
            .env
            .push(("ZUSE_LOGIN_URL_FILE".into(), file.clone().into()));
        // agy on Linux can call xdg-open directly without consulting BROWSER.
        #[cfg(target_os = "linux")]
        {
            std::fs::hard_link(&browser, dir.path().join("xdg-open")).map_err(|e| e.to_string())?;
            let path = std::env::var_os("PATH").unwrap_or_default();
            let paths = std::iter::once(dir.path().to_owned()).chain(std::env::split_paths(&path));
            options.env.push((
                "PATH".into(),
                std::env::join_paths(paths).map_err(|e| e.to_string())?,
            ));
        }
        options.browser = Some(browser);
    }
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let login = async {
        #[cfg(target_os = "linux")]
        if let Some(home) = config.antigravity_home.as_deref()
            && let Some(cli) = linux_login_program(&acp, home).await
        {
            return linux_login(cli, home, options).await;
        }
        acp.sign_in_with(options, move |SignInProgress::OpenBrowser(url)| {
            let _ = tx.try_send(url);
        })
        .await
        .map_err(|e| e.to_string())
    };
    tokio::pin!(login);
    let recorded = async {
        loop {
            if let Ok(text) = std::fs::read_to_string(&file)
                && let Some(url) = text.lines().find(|s| provider_url(s))
            {
                return url.to_owned();
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    let handoff = async {
        tokio::select! {
            Some(url) = rx.recv() => url,
            url = recorded => url,
        }
    };
    let result = tokio::select! {
        result = &mut login => result,
        url = handoff => {
            // Remote clients need the provider's original redirect for their tunnel.
            let remote = lock(state).requester.is_some();
            let link = if remote {
                url
            } else {
                serve(url, rx_status).await.map_err(|e|e.to_string())?
            };
            lock(state).url = Some(link);
            login.await
        }
    };
    result?;
    if let Some(home) = &config.antigravity_home
        && detect_antigravity_login(home, config.antigravity_keychain)
            .await
            .is_none()
    {
        return Err("Antigravity finished sign-in, but Zuse couldn't find the saved login. Check your system keyring and try again.".into());
    }
    Ok(())
}

async fn serve(url: String, mut done: watch::Receiver<Option<bool>>) -> std::io::Result<String> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let address = listener.local_addr()?;
    let path = format!("/zuse/antigravity/{}", random_url_token());
    let (body, policy) = page::antigravity_sign_in(&url);
    let headers = [
        ("cache-control", "no-store".to_string()),
        ("referrer-policy", "no-referrer".to_string()),
        ("x-content-type-options", "nosniff".to_string()),
        ("content-security-policy", policy),
    ];
    let rx = done.clone();
    let result = move || {
        let outcome = *rx.borrow();
        outcome.or_else(|| rx.has_changed().is_err().then_some(false))
    };
    let status = result.clone();
    let app = Router::new()
        .route(
            &format!("{path}/"),
            get(move || async move { (headers, Html(body)) }),
        )
        .route(
            &format!("{path}/status"),
            get(move || async move {
                (
                    if status().is_some() {
                        StatusCode::OK
                    } else {
                        StatusCode::NO_CONTENT
                    },
                    [("cache-control", "no-store")],
                )
            }),
        )
        .route(
            &format!("{path}/result"),
            get(move || async move {
                let outcome = if result() == Some(true) {
                    page::Outcome::Success
                } else {
                    page::Outcome::Failure
                };
                (
                    [
                        ("cache-control", "no-store"),
                        ("referrer-policy", "no-referrer"),
                        ("content-security-policy", page::content_security_policy()),
                    ],
                    Html(page::integration("Antigravity", outcome, None)),
                )
            }),
        );
    // The desktop removes the flow immediately after the first successful
    // poll. Keep the verified result available for the browser's next poll.
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = done.changed().await;
                tokio::time::sleep(Duration::from_secs(60)).await;
            })
            .await;
    });
    Ok(format!("http://{address}{path}/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn antigravity_browser_only_accepts_provider_destinations() {
        assert!(provider_url("http://127.0.0.1:4567/onboarding?login=true"));
        assert!(provider_url("https://accounts.google.com/o/oauth2/auth"));
        assert!(!provider_url("http://127.0.0.1:4567/admin"));
        assert!(!provider_url("https://accounts.google.com.example.org/"));
        assert!(!provider_url(
            "http://127.0.0.1@evil.example:4567/onboarding"
        ));
    }

    #[tokio::test]
    async fn antigravity_browser_tracks_the_verified_result() {
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        for outcome in [Some(true), Some(false), None] {
            let (tx, rx) = watch::channel(None);
            let base = serve(
                "http://127.0.0.1:4567/onboarding?login=true&test=1".into(),
                rx,
            )
            .await
            .unwrap();
            let get = |path: &str| client.get(format!("{base}{path}")).send();
            let start = get("").await.unwrap();
            assert_eq!(start.headers()["cache-control"], "no-store");
            let body = start.text().await.unwrap();
            assert!(body.contains("Connect Antigravity to Zuse"));
            assert!(body.contains("login=true&amp;test=1"));
            assert_eq!(
                get("status").await.unwrap().status(),
                StatusCode::NO_CONTENT
            );
            if outcome.is_some() {
                tx.send(outcome).unwrap();
            }
            drop(tx);
            assert_eq!(get("status").await.unwrap().status(), StatusCode::OK);
            let result = get("result").await.unwrap().text().await.unwrap();
            assert!(result.contains(if outcome == Some(true) {
                "Antigravity connected"
            } else {
                "Antigravity didn’t connect"
            }));
            assert!(!result.contains("onboarding?"));
        }
    }
}
