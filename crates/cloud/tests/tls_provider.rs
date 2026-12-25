//! The server opens `wss://` connections to its computers. This file is its own
//! process, with the TLS libraries the server links and nothing chosen yet.

#[tokio::test]
async fn a_secure_dial_fails_or_connects_but_never_panics() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { while listener.accept().await.is_ok() {} });

    zuse_cloud::choose_tls_provider();
    let dial = tokio::spawn(async move {
        tokio_tungstenite::connect_async(format!("wss://{address}"))
            .await
            .is_ok()
    });
    assert!(!dial.await.expect("the dial panicked"));
}

#[test]
fn the_server_chooses_before_anything_else() {
    let main = include_str!("../../../apps/cloud/src/main.rs");
    let body = main
        .split("async fn main() -> Result<()> {")
        .nth(1)
        .unwrap();
    assert!(
        body.trim_start()
            .starts_with("zuse_cloud::choose_tls_provider();")
    );
}
