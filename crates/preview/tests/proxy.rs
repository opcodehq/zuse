use bytes::Bytes;
use futures::{SinkExt, StreamExt};
use http_body_util::{BodyExt, Full, combinators::UnsyncBoxBody};
use hyper::{Request, Response, body::Incoming};
use hyper_util::rt::TokioIo;
use std::{convert::Infallible, sync::Arc, time::Duration};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, client::IntoClientRequest, protocol::Role},
};
use tokio_util::sync::CancellationToken;
use zuse_preview::{
    catalog::Catalog,
    discovery::Listener,
    mux::{self, BoxIo, Connector},
    peer::Peers,
    proxy::{self, Router},
};
fn full(value: impl Into<Bytes>) -> UnsyncBoxBody<Bytes, hyper::Error> {
    Full::new(value.into())
        .map_err(|never: Infallible| match never {})
        .boxed_unsync()
}
/// A dev server that reports the request headers it saw, redirects to its own
/// loopback origin and echoes WebSocket messages.
async fn server(stop: CancellationToken) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let socket = tokio::select! { _ = stop.cancelled() => break, value = listener.accept() => value.unwrap().0 };
            let stop = stop.clone();
            tokio::spawn(async move {
                let service = hyper::service::service_fn(
                    move |mut request: Request<Incoming>| async move {
                        let header = |name: &str| {
                            request
                                .headers()
                                .get(name)
                                .and_then(|v| v.to_str().ok())
                                .map(str::to_owned)
                        };
                        let response = match request.uri().path() {
                            "/headers" => Response::new(full(
                                serde_json::json!({"host":header("host"), "forwarded":header("x-forwarded-host"), "proto":header("x-forwarded-proto"), "hop":header("x-hop"), "origin":header("origin"), "cookie":header("cookie"), "access":header("cf-access-jwt-assertion"), "accessEmail":header("cf-access-authenticated-user-email")})
                                    .to_string(),
                            )),
                            "/redirect" => Response::builder()
                                .status(302)
                                .header(
                                    "location",
                                    format!("http://localhost:{port}/headers?q=yes"),
                                )
                                .body(full(""))
                                .unwrap(),
                            "/ws" => {
                                let accept =
                                    tokio_tungstenite::tungstenite::handshake::derive_accept_key(
                                        request.headers()["sec-websocket-key"].as_bytes(),
                                    );
                                let upgrade = hyper::upgrade::on(&mut request);
                                tokio::spawn(async move {
                                    let mut socket = WebSocketStream::from_raw_socket(
                                        TokioIo::new(upgrade.await.unwrap()),
                                        Role::Server,
                                        None,
                                    )
                                    .await;
                                    while let Some(Ok(message)) = socket.next().await {
                                        if message.is_text() && socket.send(message).await.is_err()
                                        {
                                            break;
                                        }
                                    }
                                });
                                Response::builder()
                                    .status(101)
                                    .header("connection", "upgrade")
                                    .header("upgrade", "websocket")
                                    .header("sec-websocket-accept", accept)
                                    .body(full(""))
                                    .unwrap()
                            }
                            _ => Response::new(full(format!("server:{port}"))),
                        };
                        Ok::<_, Infallible>(response)
                    },
                );
                tokio::select! { _ = stop.cancelled() => {}, _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(socket), service).with_upgrades() => {} }
            });
        }
    });
    port
}
struct Backend(Catalog);
#[async_trait::async_trait]
impl Connector for Backend {
    async fn connect(&self, id: &str) -> anyhow::Result<BoxIo> {
        Ok(Box::new(
            TcpStream::connect(self.0.local_route(id).unwrap().listener.address).await?,
        ))
    }
}
/// A catalog with one observed app on `backend`, and a router to reach it.
fn fixture(temp: &tempfile::TempDir, backend: u16, stop: &CancellationToken) -> (Catalog, Router) {
    let catalog = Catalog::open(
        temp.path().join("names.json"),
        "local".into(),
        "Laptop".into(),
    )
    .unwrap();
    catalog
        .replace_local(vec![(
            "/work/app".into(),
            Listener {
                pid: 1,
                parent: 1,
                cwd: "/work/app".into(),
                args: vec!["node".into(), "vite".into()],
                started_at: 1,
                address: ([127, 0, 0, 1], backend).into(),
                zuse_owned: true,
            },
        )])
        .unwrap();
    let connector = Arc::new(Backend(catalog.clone()));
    let local = mux::local(connector.clone(), stop.clone());
    let (peers, _) = Peers::new("local".into(), connector, stop.clone());
    let router = Router {
        catalog: catalog.clone(),
        local,
        peers,
    };
    (catalog, router)
}
#[tokio::test]
async fn local_proxy_routes_by_hostname_and_preserves_the_browser_origin() {
    let temp = tempfile::tempdir().unwrap();
    let stop = CancellationToken::new();
    let backend = server(stop.child_token()).await;
    let (catalog, router) = fixture(&temp, backend, &stop);
    let (port, _listeners) = proxy::serve(router, 0, stop.clone()).await.unwrap();
    catalog.set_proxy_status(port, None);
    let service = catalog.snapshot().services[0].clone();
    let url = service.url(port);
    let client = reqwest::Client::builder()
        .no_proxy()
        .resolve(&service.hostname, ([127, 0, 0, 1], port).into())
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let authority = format!("{}:{port}", service.hostname);
    let headers: serde_json::Value = client
        .get(format!("{url}/headers"))
        .header("connection", "x-hop")
        .header("x-hop", "remove")
        .header("origin", &url)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(headers["host"], authority);
    assert_eq!(headers["forwarded"], authority);
    assert_eq!(headers["proto"], "http");
    assert_eq!(headers["origin"], url);
    assert!(headers["hop"].is_null());
    let response = client.get(format!("{url}/redirect")).send().await.unwrap();
    assert_eq!(
        response.headers()["location"],
        format!("{url}/headers?q=yes")
    );
    for host in [
        format!("127.0.0.1:{port}"),
        format!("other.localhost:{port}"),
    ] {
        let response = client
            .get(format!("http://127.0.0.1:{port}"))
            .header("host", &host)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 502, "{host}");
    }
    stop.cancel();
}

fn access_token(actor: &str, seconds: i64) -> String {
    use base64::Engine as _;
    let encode = |value: serde_json::Value| {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::to_vec(&value).unwrap())
    };
    format!(
        "{}.{}.signature",
        encode(serde_json::json!({"alg":"RS256"})),
        encode(
            serde_json::json!({"iss":"https://team.cloudflareaccess.com","aud":["audience"],"exp":chrono::Utc::now().timestamp()+seconds,"type":"app","custom":{"sub":actor}})
        )
    )
}

#[tokio::test]
async fn cloud_ingress_scopes_hosts_strips_access_credentials_and_retires_streams() {
    let temp = tempfile::tempdir().unwrap();
    let stop = CancellationToken::new();
    let backend = server(stop.child_token()).await;
    let (catalog, router) = fixture(&temp, backend, &stop);
    let service = catalog.snapshot().services[0].clone();
    let port = proxy::serve_cloud(router, service.id.clone(), stop.clone())
        .await
        .unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let base = format!("http://127.0.0.1:{port}");
    let jwt = access_token("user-owner", 600);
    let status = |host: &'static str, method: reqwest::Method, jwt: Option<String>| {
        let mut request = client.request(method, &base).header("host", host);
        if let Some(jwt) = jwt {
            request = request.header("cf-access-jwt-assertion", jwt);
        }
        async move { request.send().await.unwrap().status() }
    };
    let get = reqwest::Method::GET;
    let host = "app.preview.example";
    assert_eq!(
        status(host, get.clone(), Some(jwt.clone())).await,
        502,
        "no link yet"
    );
    catalog
        .set_cloud_link(
            &service.id,
            Some((
                "https://app.preview.example".into(),
                zuse_protocol::cloud_previews::AccessScope {
                    subjects: vec!["user-owner".into()],
                    audience: "audience".into(),
                    issuer: "https://team.cloudflareaccess.com".into(),
                },
            )),
        )
        .unwrap();
    for (host, method, jwt) in [
        (host, get.clone(), None),
        (host, get.clone(), Some(access_token("user-other", 600))),
        (host, get.clone(), Some(access_token("user-owner", -1))),
        ("other.preview.example", get.clone(), Some(jwt.clone())),
        (host, reqwest::Method::CONNECT, Some(jwt.clone())),
    ] {
        assert_eq!(status(host, method, jwt).await, 502, "{host}");
    }
    let headers = client
        .get(format!("{base}/headers"))
        .header("host", host)
        .header("cf-access-jwt-assertion", &jwt)
        .header("origin", "https://app.preview.example")
        .header("cf-access-authenticated-user-email", "private-email")
        .header(
            "cookie",
            "CF_Authorization=private-cookie; app_session=keep",
        )
        .header("x-forwarded-proto", "http")
        .header("x-forwarded-host", "attacker.example")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let forwarded: serde_json::Value = serde_json::from_str(&headers).unwrap();
    assert_eq!(forwarded["host"], format!("localhost:{backend}"));
    assert_eq!(forwarded["forwarded"], host);
    assert_eq!(forwarded["proto"], "https");
    assert_eq!(forwarded["origin"], "https://app.preview.example");
    assert_eq!(forwarded["cookie"], "app_session=keep");
    assert!(forwarded["access"].is_null());
    assert!(forwarded["accessEmail"].is_null());
    assert!(!headers.contains("private-"), "{headers}");
    assert!(catalog.cloud_activity(&service.id).is_some());
    let response = client
        .get(format!("{base}/redirect"))
        .header("cf-access-jwt-assertion", &jwt)
        .header("host", host)
        .send()
        .await
        .unwrap();
    assert_eq!(
        response.headers()["location"],
        "https://app.preview.example/headers?q=yes"
    );
    assert_eq!(response.headers()["cache-control"], "no-store");
    let mut request = format!("ws://127.0.0.1:{port}/ws")
        .into_client_request()
        .unwrap();
    request.headers_mut().insert("host", host.parse().unwrap());
    request
        .headers_mut()
        .insert("cf-access-jwt-assertion", jwt.parse().unwrap());
    let (mut websocket, _) = tokio_tungstenite::connect_async(request).await.unwrap();
    websocket.send(Message::Text("live".into())).await.unwrap();
    assert_eq!(
        websocket.next().await.unwrap().unwrap(),
        Message::Text("live".into())
    );
    stop.cancel();
    let ended = tokio::time::timeout(Duration::from_secs(2), websocket.next())
        .await
        .unwrap();
    assert!(ended.is_none_or(|result| result.is_err() || matches!(result, Ok(Message::Close(_)))));
}
