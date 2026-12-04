use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::{Router, http::HeaderMap, http::StatusCode, routing::get};
use tokio::sync::watch;
use zuse_engine::agent_accounts::SetClaudeConnection;
use zuse_engine::{AgentAccounts, AgentAccountsConfig};
use zuse_protocol::RunRequest;

#[derive(Clone)]
struct Proxy {
    address: String,
    held: Arc<Mutex<HashSet<String>>>,
    waiting: watch::Sender<usize>,
    open: watch::Sender<bool>,
}

impl Proxy {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = Self {
            address: format!("http://{}", listener.local_addr().unwrap()),
            held: Default::default(),
            waiting: watch::channel(0).0,
            open: watch::channel(true).0,
        };
        let state = proxy.clone();
        let app = Router::new().route(
            "/v1/models",
            get(move |headers: HeaderMap| {
                let state = state.clone();
                async move {
                    let key = headers.get("x-api-key").and_then(|v| v.to_str().ok());
                    if state.held.lock().unwrap().contains(key.unwrap_or_default()) {
                        let mut open = state.open.subscribe();
                        state.waiting.send_modify(|waiting| *waiting += 1);
                        let _ = open.wait_for(|open| *open).await;
                    }
                    (StatusCode::OK, r#"{"data":[{"id":"claude-haiku-4-5"}]}"#)
                }
            }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        proxy
    }

    fn hold(&self, key: &str) {
        self.open.send_replace(false);
        self.waiting.send_replace(0);
        self.held.lock().unwrap().insert(key.into());
    }

    async fn checking(&self, count: usize) {
        let mut waiting = self.waiting.subscribe();
        let reached = waiting.wait_for(|waiting| *waiting >= count);
        let reached = tokio::time::timeout(Duration::from_secs(10), reached)
            .await
            .is_ok();
        let seen = *self.waiting.borrow();
        assert!(reached, "expected {count} checks at the proxy, saw {seen}");
    }

    fn release(&self) {
        self.held.lock().unwrap().clear();
        self.open.send_replace(true);
    }
}

fn save(proxy: &Proxy, key: Option<&str>) -> SetClaudeConnection {
    SetClaudeConnection {
        base_url: Some(proxy.address.clone()),
        api_key: key.map(str::to_owned),
        enabled: None,
    }
}

async fn launches_on(accounts: &AgentAccounts) -> (String, String) {
    let request: RunRequest = serde_json::from_value(serde_json::json!({"prompt":"hi",
        "cwd":"/tmp","sandbox":"read-only","modelOptions":{"zuseClaudeConnection":"proxy"}}))
    .unwrap();
    let env = accounts.claude_launch_environment(Some(&request)).await;
    let env = env.unwrap().expect("a proxy chat launches on its proxy");
    let named = |name| env.get(name).unwrap().to_owned();
    (named("ANTHROPIC_BASE_URL"), named("ANTHROPIC_AUTH_TOKEN"))
}

#[tokio::test]
async fn a_proxy_saved_or_rotated_mid_check_wins_in_every_order() {
    let home = tempfile::tempdir().unwrap();
    let (found, saved) = (Proxy::start().await, Proxy::start().await);
    let port = found.address.rsplit(':').next().unwrap();
    let config = home.path().join(".cli-proxy-api");
    std::fs::create_dir_all(&config).unwrap();
    let keys = format!("port: {port}\napi-keys:\n  - found\n");
    std::fs::write(config.join("config.yaml"), keys).unwrap();
    unsafe {
        std::env::set_var("HOME", home.path());
        std::env::set_var("USERPROFILE", home.path());
    }
    let on_found = (found.address.clone(), "found".to_owned());
    let on_saved = (saved.address.clone(), "saved".to_owned());

    for order in ["before discovery", "during discovery", "after discovery"] {
        let dir = tempfile::tempdir().unwrap();
        let accounts = AgentAccounts::new(AgentAccountsConfig::isolated(dir.path()));
        if order == "before discovery" {
            accounts
                .set_claude_connection(save(&saved, Some("saved")))
                .await
                .unwrap();
        }
        if order == "during discovery" {
            found.hold("found");
        }
        let (launched, view, ()) = tokio::join!(
            launches_on(&accounts),
            accounts.get_claude_connection(),
            async {
                if order == "during discovery" {
                    found.checking(2).await;
                    accounts
                        .set_claude_connection(save(&saved, Some("saved")))
                        .await
                        .unwrap();
                    found.release();
                }
            }
        );
        let expected = if order == "after discovery" {
            &on_found
        } else {
            &on_saved
        };
        assert_eq!(
            (&launched, view.base_url.as_ref(), view.saved),
            (expected, Some(&expected.0), order != "after discovery"),
            "the launch and the Settings view with a save {order}"
        );
        if order == "after discovery" {
            accounts
                .set_claude_connection(save(&saved, Some("saved")))
                .await
                .unwrap();
        }
        assert_eq!(launches_on(&accounts).await, on_saved, "{order}");
    }

    for order in [
        "rotated first",
        "rotated mid-check",
        "toggled mid-check",
        "rotated last",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let accounts = AgentAccounts::new(AgentAccountsConfig::isolated(dir.path()));
        accounts
            .set_claude_connection(save(&saved, Some("retired")))
            .await
            .unwrap();
        let rotate = || accounts.set_claude_connection(save(&saved, Some("current")));
        if order == "rotated first" {
            rotate().await.unwrap();
        }
        if order.ends_with("mid-check") {
            saved.hold("retired");
        }
        let (kept, ()) = tokio::join!(accounts.set_claude_connection(save(&saved, None)), async {
            if order.ends_with("mid-check") {
                saved.checking(1).await;
                if order == "rotated mid-check" {
                    rotate().await.unwrap();
                    saved.release();
                } else {
                    let off = SetClaudeConnection {
                        enabled: Some(false),
                        ..Default::default()
                    };
                    let (toggled, ()) = tokio::join!(accounts.set_claude_connection(off), async {
                        saved.checking(2).await;
                        saved.release();
                    });
                    assert!(!toggled.unwrap().enabled);
                }
            }
        });
        assert_eq!(
            kept.is_err(),
            order == "rotated mid-check",
            "{order}: {kept:?}"
        );
        if order == "rotated last" {
            rotate().await.unwrap();
        }
        let key = if order == "toggled mid-check" {
            "retired"
        } else {
            "current"
        };
        assert_eq!(
            launches_on(&accounts).await.1,
            key,
            "a save {order} never brings back a retired key"
        );
    }

    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gone = format!("port: {}\n", closed.local_addr().unwrap().port());
    drop(closed);
    let dir = tempfile::tempdir().unwrap();
    let accounts = AgentAccounts::new(AgentAccountsConfig::isolated(dir.path()));
    let request: RunRequest = serde_json::from_value(serde_json::json!({"prompt":"hi",
        "cwd":"/tmp","sandbox":"read-only","modelOptions":{"zuseClaudeConnection":"proxy"}}))
    .unwrap();
    found.hold("found");
    let (launch, ()) = tokio::join!(accounts.claude_launch_environment(Some(&request)), async {
        found.checking(1).await;
        std::fs::write(config.join("config.yaml"), &gone).unwrap();
        accounts.forget_claude_proxy().await.unwrap();
        found.release();
    });
    assert!(
        launch.is_err(),
        "a launch that started before Forget never uses the forgotten proxy"
    );
    assert_eq!(
        accounts.get_claude_connection().await.base_url,
        None,
        "a discovery from before Forget never brings the forgotten proxy back"
    );

    accounts
        .set_claude_connection(save(&saved, Some("")))
        .await
        .unwrap();
    saved.hold("");
    let (resaved, ()) = tokio::join!(accounts.set_claude_connection(save(&saved, None)), async {
        saved.checking(1).await;
        accounts.forget_claude_proxy().await.unwrap();
        saved.release();
    });
    assert!(resaved.is_err(), "{resaved:?}");
    assert!(
        !accounts.get_claude_connection().await.saved,
        "an address-only save never undoes Forget"
    );

    let elsewhere = Proxy::start().await;
    accounts
        .set_claude_connection(save(&saved, Some("")))
        .await
        .unwrap();
    elsewhere.hold("");
    let (moved, ()) = tokio::join!(
        accounts.set_claude_connection(save(&elsewhere, None)),
        async {
            elsewhere.checking(1).await;
            accounts.forget_claude_proxy().await.unwrap();
            elsewhere.release();
        }
    );
    assert!(moved.is_err(), "{moved:?}");
    assert!(
        !accounts.get_claude_connection().await.saved,
        "an address-only move to another proxy never undoes Forget"
    );
    accounts
        .set_claude_connection(save(&elsewhere, None))
        .await
        .unwrap();
    let view = accounts.get_claude_connection().await;
    assert_eq!(
        (view.saved, view.base_url),
        (true, Some(elsewhere.address.clone())),
        "a save started after Forget still takes"
    );

    elsewhere.hold("explicit");
    let (keyed, ()) = tokio::join!(
        accounts.set_claude_connection(save(&elsewhere, Some("explicit"))),
        async {
            elsewhere.checking(1).await;
            accounts.forget_claude_proxy().await.unwrap();
            elsewhere.release();
        }
    );
    assert!(keyed.is_err(), "{keyed:?}");
    assert!(
        !accounts.get_claude_connection().await.saved,
        "a save with its own key never undoes Forget either"
    );
}

async fn answering(reply: &'static [u8]) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = [0u8; 4096];
                let _ = socket.read(&mut request).await;
                let _ = socket.write_all(reply).await;
            });
        }
    });
    address
}

#[tokio::test]
async fn a_reply_that_breaks_off_is_a_connection_failure() {
    let dir = tempfile::tempdir().unwrap();
    let accounts = AgentAccounts::new(AgentAccountsConfig::isolated(dir.path()));
    let check = async |reply: &'static [u8]| {
        let address = answering(reply).await;
        let saved = accounts
            .set_claude_connection(SetClaudeConnection {
                base_url: Some(address.clone()),
                api_key: Some("key".into()),
                enabled: None,
            })
            .await;
        (address, saved.unwrap_err().to_string())
    };
    let (address, broken) = check(
        b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 400\r\n\r\n{\"data\":[",
    )
    .await;
    assert!(
        broken.contains(&address) && !broken.contains("isn't a model list"),
        "{broken}"
    );
    let (_, unlisted) =
        check(b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\n\r\n{}")
            .await;
    assert!(
        unlisted.contains("The reply isn't a model list."),
        "{unlisted}"
    );
}
