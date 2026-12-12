use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};
use tokio_rustls::{TlsAcceptor, rustls};

#[derive(Clone)]
pub struct Merchant {
    address: SocketAddr,
    certificate: reqwest::Certificate,
    pub posts: Arc<Mutex<Vec<String>>>,
    pub total: Arc<Mutex<String>>,
}

impl Merchant {
    pub async fn start(port: u16) -> Self {
        let material =
            rcgen::generate_simple_self_signed(vec!["shop.test".into(), "other.test".into()])
                .unwrap();
        let certificate = reqwest::Certificate::from_der(material.cert.der()).unwrap();
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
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
        let listener = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
        let shop = Self {
            address: listener.local_addr().unwrap(),
            certificate,
            posts: Default::default(),
            total: Arc::new(Mutex::new("24.95".into())),
        };
        let server = shop.clone();
        tokio::spawn(async move {
            loop {
                let (tcp, _) = listener.accept().await.unwrap();
                let stream = acceptor.accept(tcp).await.unwrap();
                let mut reader = BufReader::new(stream);
                let mut request = String::new();
                reader.read_line(&mut request).await.unwrap();
                let target = request.split_whitespace().nth(1).unwrap();
                let order = if target == "/unclear" {
                    "order43"
                } else {
                    "order42"
                };
                let mut length = 0;
                let mut matched = false;
                let mut key = false;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).await.unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    let header = line.to_ascii_lowercase();
                    if let Some(n) = header.strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap();
                    }
                    matched |= header.trim() == "if-match: \"revision1\"";
                    key |= header.trim() == format!("idempotency-key: {order}");
                }
                let (status, body) = if request.starts_with("GET ") {
                    let total = server.total.lock().unwrap().clone();
                    let page = match target {
                        "/login" => r#"<form method="post" action="/login" data-zuse="login"><input type="text" name="username" autocomplete="username"/><input type="password" name="current-password" autocomplete="current-password"/><input type="text" name="otp" aria-label="Verification code"/></form>"#.into(),
                        "/checkout" | "/unclear" => format!(r#"<form method="post" action="{target}" data-zuse="checkout" data-merchant="Orchard Supply" data-order="{order}" data-description="One garden apron" data-total="{total}" data-currency="USD"><input type="text" name="cc-number" autocomplete="cc-number"/><input type="text" name="cc-csc" aria-label="Security code"/></form>"#),
                        "/fields" => r#"<form method="post" action="/fields" data-zuse="fields"><input type="text" name="member" aria-label="Member number"/></form>"#.into(),
                        _ => r#"<form method="post" action="/missing" data-zuse="checkout"><input type="text" name="cc-number"/></form>"#.into(),
                    };
                    ("200 OK", page)
                } else {
                    assert!(request.starts_with("POST ") && matched);
                    let mut body = vec![0; length];
                    reader.read_exact(&mut body).await.unwrap();
                    let body = String::from_utf8(body).unwrap();
                    server.posts.lock().unwrap().push(body.clone());
                    let status = match target {
                        "/unclear" => {
                            assert!(key);
                            continue;
                        }
                        "/checkout" => {
                            assert!(key);
                            "201 Created\r\nZuse-Completed-Order: order42"
                        }
                        "/fields" => "422 Unprocessable Content",
                        _ => "204 No Content",
                    };
                    (
                        status,
                        if target == "/login" {
                            String::new()
                        } else {
                            body
                        },
                    )
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: text/html\r\nETag: \"revision1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                reader.get_mut().write_all(reply.as_bytes()).await.unwrap();
                let _ = reader.get_mut().shutdown().await;
            }
        });
        shop
    }

    pub fn client(&self, host: &str) -> reqwest::ClientBuilder {
        reqwest::Client::builder()
            .tls_built_in_root_certs(false)
            .add_root_certificate(self.certificate.clone())
            .resolve(host, self.address)
    }
}
