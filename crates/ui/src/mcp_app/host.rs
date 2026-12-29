//! Serves one view's page to its browser surface, on this computer only.
//!
//! The surface shows a page of ours, which holds the shell
//! (`zuse_mcp_apps::SHELL`) in a frame without an origin and passes messages
//! between it and the app. The page's address is a secret the shell never
//! learns, so nothing inside the shell can reach the app another way.
use axum::{
    Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, header},
    response::{
        Html, IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{convert::Infallible, sync::Arc};
use tokio::sync::{Mutex, mpsc};

/// The largest message the shell sends: a file to save.
const MAX_MESSAGE: usize = 16 * 1024 * 1024;

const PAGE: &str = r#"<!doctype html><html><head><meta charset="utf-8">
<style>html,body,iframe{margin:0;width:100%;height:100%;border:0;display:block;overflow:hidden}iframe{border-radius:11px}</style></head><body>
<iframe sandbox="allow-scripts allow-forms" referrerpolicy="no-referrer" src="$shell"></iframe><script>
const shell = document.querySelector("iframe");
let sent = Promise.resolve();
addEventListener("message", (event) => {
  if (event.source !== shell.contentWindow) return;
  const body = JSON.stringify(event.data);
  sent = sent.then(() => fetch("message", { method: "POST", body })).catch(() => {});
});
new EventSource("events").onmessage = (event) => {
  const message = JSON.parse(event.data);
  if (message.context) {
    const { theme, displayMode, styles } = message.context;
    Object.assign(document.documentElement.style, { colorScheme: theme, background: styles.variables["--color-background-primary"] });
    shell.style.borderRadius = displayMode === "fullscreen" ? 0 : "";
  }
  shell.contentWindow.postMessage(message, "*");
};
</script></body></html>"#;

pub(super) struct Host {
    pub url: String,
    pub shell: Shell,
    server: tokio::task::AbortHandle,
}

/// The way to one page's shell. What is sent after the page is gone is lost.
#[derive(Clone)]
pub(super) struct Shell(mpsc::UnboundedSender<String>);

impl Shell {
    pub fn send(&self, message: &Value) {
        let _ = self.0.send(message.to_string());
    }

    /// Answer the request the page sent as `id`.
    pub fn reply(&self, id: u64, reply: Result<Value, String>) {
        self.send(&match reply {
            Ok(reply) => json!({ "type": "reply", "id": id, "reply": reply }),
            Err(error) => json!({ "type": "reply", "id": id, "error": error }),
        });
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.server.abort();
    }
}

#[derive(Clone)]
struct Served {
    origin: Arc<str>,
    page: Arc<str>,
    allowlist: Arc<str>,
    to_shell: Arc<Mutex<mpsc::UnboundedReceiver<String>>>,
    from_shell: mpsc::UnboundedSender<Value>,
}

impl Host {
    /// Start on `runtime`. What the shell says arrives at `from_shell`.
    pub fn start(
        runtime: &tokio::runtime::Handle,
        domains: &zuse_mcp_apps::Domains,
        from_shell: mpsc::UnboundedSender<Value>,
    ) -> std::io::Result<Self> {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let origin = format!("http://{}", listener.local_addr()?);
        let (secret, shell) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        let (to_shell, messages) = mpsc::unbounded_channel();
        let served = Served {
            origin: origin.as_str().into(),
            page: PAGE.replace("$shell", &format!("/{shell}")).into(),
            allowlist: domains.connection_allowlist().into(),
            to_shell: Arc::new(Mutex::new(messages)),
            from_shell,
        };
        let router = Router::new()
            .route(&format!("/{secret}/"), get(page))
            .route(&format!("/{secret}/events"), get(events))
            .route(&format!("/{secret}/message"), post(message))
            .route(&format!("/{shell}"), get(shell_page))
            .layer(DefaultBodyLimit::max(MAX_MESSAGE))
            .with_state(served);
        let server = runtime.spawn(async move {
            let served =
                async { axum::serve(tokio::net::TcpListener::from_std(listener)?, router).await };
            if let Err(error) = served.await {
                tracing::warn!(%error, "a view's page is no longer served");
            }
        });
        Ok(Self {
            url: format!("{origin}/{secret}/"),
            shell: Shell(to_shell),
            server: server.abort_handle(),
        })
    }
}

async fn page(State(served): State<Served>) -> Html<String> {
    Html(served.page.to_string())
}

async fn shell_page(State(served): State<Served>) -> Response {
    (
        [("connection-allowlist", served.allowlist.to_string())],
        Html(zuse_mcp_apps::SHELL),
    )
        .into_response()
}

/// Messages to the shell, one page at a time.
async fn events(State(served): State<Served>) -> impl IntoResponse {
    let messages = served.to_shell.lock_owned().await;
    let stream = futures::stream::unfold(messages, |mut messages| async {
        let message = messages.recv().await?;
        Some((
            Ok::<_, Infallible>(Event::default().data(message)),
            messages,
        ))
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

/// A message from the shell, which only our own page passes on.
async fn message(State(served): State<Served>, headers: HeaderMap, body: String) -> StatusCode {
    let ours = headers
        .get(header::ORIGIN)
        .is_some_and(|origin| origin.as_bytes() == served.origin.as_bytes());
    match serde_json::from_str(&body) {
        Ok(message) if ours => {
            let _ = served.from_shell.send(message);
            StatusCode::NO_CONTENT
        }
        _ => StatusCode::BAD_REQUEST,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt as _;

    #[tokio::test]
    async fn carries_messages_both_ways_for_its_own_page_only() {
        let (from_shell, mut heard) = mpsc::unbounded_channel();
        let host = Host::start(
            &tokio::runtime::Handle::current(),
            &zuse_mcp_apps::Domains::default(),
            from_shell,
        )
        .unwrap();
        let client = reqwest::Client::new();
        let page = client.get(&host.url).send().await.unwrap();
        let page = page.text().await.unwrap();
        let origin = host
            .url
            .splitn(4, '/')
            .take(3)
            .collect::<Vec<_>>()
            .join("/");

        // The shell is framed without an origin and never sees the secret.
        assert!(page.contains(r#"sandbox="allow-scripts allow-forms""#));
        let shell = page.split("src=\"").nth(1).unwrap().split('"').next();
        let shell = format!("{origin}{}", shell.unwrap());
        assert!(!shell.contains(host.url.trim_end_matches('/').rsplit('/').next().unwrap()));
        let shell = client.get(shell).send().await.unwrap();
        assert_eq!(
            shell.headers()["connection-allowlist"],
            "(response-origin);webrtc=allow"
        );

        host.shell.send(&json!({ "type": "close" }));
        let events = client.get(format!("{}events", host.url));
        let mut events = events.send().await.unwrap().bytes_stream();
        let event = events.next().await.unwrap().unwrap();
        assert_eq!(event.as_ref(), b"data: {\"type\":\"close\"}\n\n");

        let post = async |origin: &str| {
            let request = client.post(format!("{}message", host.url));
            let request = request.header("origin", origin).body(r#"{"type":"ready"}"#);
            request.send().await.unwrap().status()
        };
        assert_eq!(post("null").await, StatusCode::BAD_REQUEST);
        assert_eq!(post(&origin).await, StatusCode::NO_CONTENT);
        assert_eq!(heard.recv().await.unwrap(), json!({ "type": "ready" }));
        assert!(heard.try_recv().is_err());

        let guess = client.get(format!("{origin}/{}/", uuid::Uuid::new_v4()));
        assert_eq!(guess.send().await.unwrap().status(), StatusCode::NOT_FOUND);
        let url = host.url.clone();
        drop(host);
        tokio::task::yield_now().await;
        assert!(client.get(url).send().await.is_err());
    }
}
