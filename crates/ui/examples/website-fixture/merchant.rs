use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::oneshot,
};
use tokio_rustls::{TlsAcceptor, rustls};

type Pause = Arc<Mutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>>;

#[derive(Clone)]
pub struct Merchant {
    address: SocketAddr,
    certificate: reqwest::Certificate,
    pub posts: Arc<Mutex<Vec<String>>>,
    requests: Arc<std::sync::atomic::AtomicUsize>,
    pub total: Arc<Mutex<String>>,
    notice: Arc<Mutex<String>>,
    pub before_send: Pause,
    pub after_send: Pause,
}

impl Merchant {
    pub fn set_notice(&self, notice: &str) {
        *self.notice.lock().unwrap() = notice.to_owned();
    }

    pub fn request_count(&self) -> usize {
        self.requests.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn port(&self) -> u16 {
        self.address.port()
    }

    pub fn hold_response(pause: &Pause) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (accepted, received) = oneshot::channel();
        let (release, resume) = oneshot::channel();
        *pause.lock().unwrap() = Some((accepted, resume));
        (received, release)
    }

    pub async fn start(port: u16, reopen: bool) -> Self {
        let material =
            rcgen::generate_simple_self_signed(vec!["shop.test".into(), "other.test".into()])
                .unwrap();
        let certificate = reqwest::Certificate::from_der(material.cert.der()).unwrap();
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![material.cert.der().clone()],
                rustls::pki_types::PrivatePkcs8KeyDer::from(material.signing_key.serialize_der())
                    .into(),
            )
            .unwrap();
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind(("127.0.0.1", port))
            .await
            .unwrap_or_else(|error| {
                panic!("Could not bind the synthetic merchant on port {port}: {error}")
            });
        let shop = Self {
            address: listener.local_addr().unwrap(),
            certificate,
            posts: Default::default(),
            requests: Default::default(),
            total: Arc::new(Mutex::new("24.95".into())),
            notice: Default::default(),
            before_send: Default::default(),
            after_send: Default::default(),
        };
        let server = shop.clone();
        tokio::spawn(async move {
            'connections: loop {
                let (tcp, _) = listener.accept().await.unwrap();
                server
                    .requests
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Ok(stream) = acceptor.accept(tcp).await else {
                    continue;
                };
                let mut reader = BufReader::new(stream);
                let mut request = String::new();
                if reader.read_line(&mut request).await.is_err() || !request.ends_with('\n') {
                    continue;
                }
                let target = request.split_whitespace().nth(1).unwrap();
                let order = if matches!(target, "/unclear" | "/lost") {
                    "order43"
                } else {
                    "Order42"
                };
                let mut length = 0;
                let mut key = false;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).await.is_err() || !line.ends_with('\n') {
                        continue 'connections;
                    }
                    if line.trim().is_empty() {
                        break;
                    }
                    let (name, value) = line.split_once(':').unwrap();
                    if name.eq_ignore_ascii_case("content-length") {
                        length = value.trim().parse().unwrap();
                    } else if name.eq_ignore_ascii_case("idempotency-key") {
                        assert_eq!(value.trim(), order);
                        key = true;
                    }
                }
                let (status, body) = if request.starts_with("GET ") {
                    let total = server.total.lock().unwrap().clone();
                    let form = match target {
                        "/login" => {
                            let username = r#"<input name="account" autocomplete="username" required>"#;
                            let password = r#"<label for="password">Password</label><input id="password" type="password" name="password" autocomplete="current-password" required>"#;
                            let login = if reopen { format!("{password}{username}") } else { format!("{username}{password}") };
                            let extra = if reopen { r#"<input name="nickname" placeholder="Nickname">"# } else { "" };
                            format!(r#"<form method="POST" action="session"><p>Sign in to view your order history</p><input type=hidden name=csrf value="signed&amp;state">{login}<input name=otp autocomplete=one-time-code aria-label="Verification code" required>{extra}<button>Sign in</button></form>"#)
                        }
                        "/described" => {
                            let description = server.notice.lock().unwrap();
                            format!(r#"<form method=post action="/session">
                                <input name=account autocomplete=username {description}>
                                <input type=password name=password autocomplete=current-password>
                                <button>Sign in</button></form>"#)
                        }
                        "/verify" => r#"<span id=first>Password</span> <span id=second>Current</span> <span id=first>One-time password</span>
                            <form method=post action="/session">
                            <input name=account autocomplete=username required>
                            <input aria-labelledby="second first second" type=password name=password autocomplete=current-password>
                            <label>PIN <input name=loginPin type=password autocomplete=current-password></label>
                            <button aria-labelledby="second first second">Sign in</button></form>"#.into(),
                        "/sms" => r#"<form method=post action="/session">
                            <input name=account autocomplete=username required>
                            <label for=password>Enter the code we sent by SMS</label>
                            <input id=password type=password name=password autocomplete=current-password required>
                            <label>From your authenticator <input name=accountPassword type=password autocomplete=current-password></label>
                            <button>Sign in</button></form>"#.into(),
                        "/referenced" => r#"<span id=action>Continue</span><script type=text/plain id=action>Place order</script>
                            <form method=post action="/session">
                            <input name=account autocomplete=username><input name=password type=password autocomplete=current-password>
                            <button aria-labelledby="action action">Continue</button></form>"#.into(),
                        "/submit" => r#"<form method=post action="/session">
                            <input name=account autocomplete=username><input name=password type=password autocomplete=current-password>
                            <button aria-label="Place order">Continue</button></form>"#.into(),
                        "/saved" | "/continue" | "/history" | "/records" | "/statements" | "/activity" | "/schedule" => {
                            let terms = if target == "/saved" {
                                "<p>Order 4821. Total USD 24.95. By continuing you authorize us to charge your saved card.</p>"
                            } else { "" };
                            let notice = server.notice.lock().unwrap();
                            let (submit, footer) = match target {
                                "/history" => ("<input type=submit value=Submit>", "<footer>By signing in, you agree to the Terms of Service.</footer>"),
                                "/records" => ("<button>View past charges</button>", ""),
                                "/statements" => (r#"<input type=submit value="View payment history" aria-label="See previous orders">"#, ""),
                                "/activity" => (r#"<input type=submit value="Order and payment history" aria-label="View orders, invoices and charges">"#, ""),
                                "/schedule" => ("<button>View payment schedule and authorize monthly withdrawals</button>", ""),
                                _ => ("<button>Continue</button>", ""),
                            };
                            format!(r#"<form method=post action="/session">{notice}
                                <input type=text name=account autocomplete=username>
                                <input name=password type=password autocomplete=current-password>
                                {terms}{submit}</form>{footer}"#)
                        }
                        "/register" => r#"<form method=post action="/submit">
                            <span>24.95 USD</span><input type=hidden name=order_id value=order99>
                            <label>Card number <input name=creditCardNumber></label>
                            <label>Expiration date <input name=expirationDate></label>
                            <label>Security code <input type=password name=cardCode></label>
                            <button>Pay</button></form>"#.into(),
                        "/details" => r#"<label for=x>Credit card number</label><form method=post action="/submit">
                            <input id=x name=account><input type=password name=pass><button>Continue</button></form>"#.into(),
                        "/checkout" | "/unclear" => {
                            let action = if target == "/checkout" { "/pay" } else { "/lost" };
                            format!(r#"<form method=post action="{action}">
                              <input type=hidden name=merchant value="Orchard Supply">
                              <input type=hidden name=order_id value="{order}">
                              <input type=hidden name=item_name value="One garden apron">
                              <input type=hidden name=amount value="{total}">
                              <input type=hidden name=currency value=USD>
                              <label for=pan>Card number</label>
                              <input id=pan name=card_number autocomplete=cc-number required>
                              <input name=cvv autocomplete=cc-csc aria-label="Security code" required>
                              <input name=middle autocomplete=cc-additional-name aria-label="Middle name">
                              <button>Pay</button></form>"#)
                        }
                        "/fields" => r#"<form method=post action="/membership">
                            <textarea name=member aria-label="Member number" required></textarea>
                            <input name=region><input name=district><input name=branch>
                            <button>Continue</button></form>"#.into(),
                        "/shared-label" => {
                            let help = "Enter your delivery details. ".repeat(110);
                            let fields = (1..=11)
                                .map(|i| {
                                    format!(r#"<input name=line{i} aria-label="Line {i}" aria-labelledby=help>"#)
                                })
                                .collect::<String>();
                            format!(r#"<p id=help>{help}</p><form method=post action="/session">{fields}
                                <input type=password name=password><button>Continue</button></form>"#)
                        }
                        "/oversize" => format!(r#"<form method=post action="/contact">
                            <input type=tel name=phone autocomplete="section-{} tel" required>
                            <button>Continue</button></form>"#, "x".repeat(300_000)),
                        "/contact" => {
                            let shipping = r#"<input name=ship_zip autocomplete="shipping postal-code" required>"#;
                            let phone = r#"<input type=tel name=phone autocomplete=tel required>"#;
                            let fields = if reopen {
                                format!(r#"<input name=bill_zip autocomplete="billing postal-code">
                                    {shipping}{phone}<input name=alternate autocomplete=tel>"#)
                            } else {
                                format!(r#"{phone}{shipping}<span id=verify>Enter the code we sent by SMS</span>
                                    <input name=alternate autocomplete=tel aria-describedby=verify>"#)
                            };
                            format!(r#"<form method=post action="/contact">{fields}<button>Save</button></form>"#)
                        }
                        _ => r#"<form method=post><input name=card_number autocomplete=cc-number></form>"#.into(),
                    };
                    (
                        "200 OK",
                        format!(
                            "<!doctype html><html><head><title>Orchard Supply</title></head><body><main>{form}</main></body></html>"
                        ),
                    )
                } else {
                    assert!(request.starts_with("POST "));
                    let mut body = vec![0; length];
                    if reader.read_exact(&mut body).await.is_err() {
                        continue;
                    }
                    let body = String::from_utf8(body).unwrap();
                    server.posts.lock().unwrap().push(body.clone());
                    let status = match target {
                        "/lost" => {
                            assert!(key);
                            continue;
                        }
                        "/pay" => {
                            assert!(key);
                            "201 Created\r\nZuse-Completed-Order: Order42"
                        }
                        "/membership" => "422 Unprocessable Content",
                        "/session" | "/contact" => "204 No Content",
                        _ => panic!("Unexpected form action"),
                    };
                    (
                        status,
                        if matches!(target, "/session" | "/contact") {
                            String::new()
                        } else {
                            body
                        },
                    )
                };
                let pause = if request.starts_with("GET ") {
                    &server.before_send
                } else {
                    &server.after_send
                }
                .lock()
                .unwrap()
                .take();
                if let Some((accepted, resume)) = pause {
                    accepted.send(()).unwrap();
                    resume.await.unwrap();
                }
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                if reader.get_mut().write_all(reply.as_bytes()).await.is_err() {
                    continue;
                }
                let _ = reader.get_mut().shutdown().await;
            }
        });
        let mut roots = rustls::RootCertStore::empty();
        roots.add(material.cert.der().clone()).unwrap();
        let client = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let connector = tokio_rustls::TlsConnector::from(Arc::new(client));
        for partial in [
            "GET /login HTTP/1.1\r\nCont",
            "POST /session HTTP/1.1\r\nContent-Length: 5\r\n\r\nabc",
        ] {
            let tcp = tokio::net::TcpStream::connect(shop.address).await.unwrap();
            let mut stream = connector
                .connect("shop.test".try_into().unwrap(), tcp)
                .await
                .unwrap();
            stream.write_all(partial.as_bytes()).await.unwrap();
            stream.shutdown().await.unwrap();
        }
        shop
    }
}
#[async_trait::async_trait]
impl zuse_engine::website::Connector for Merchant {
    async fn connect(&self, url: &reqwest::Url) -> Option<reqwest::ClientBuilder> {
        let host = url.host_str()?;
        if !matches!(host, "other.test" | "shop.test") || url.port() != Some(self.address.port()) {
            return None;
        }
        Some(
            reqwest::Client::builder()
                .tls_built_in_root_certs(false)
                .add_root_certificate(self.certificate.clone())
                .resolve(host, self.address),
        )
    }
}
