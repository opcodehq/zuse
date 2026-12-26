//! A port of one computer opened on another, over a real RPC client.
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use zuse_preview::{
    forward::{Carry, PortForward},
    tunnel::{RemotePort, Tunnels},
};
use zuse_protocol::methods;
use zuse_rpc::{RpcClient, RpcError, RpcReply, RpcService, memory_client, parse_params};

struct Host(Tunnels);
#[async_trait::async_trait]
impl RpcService for Host {
    async fn handle(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        match method {
            methods::OPEN_PORT_TUNNEL => self.0.open(parse_params(params)?).await,
            methods::WRITE_PORT_TUNNEL => {
                self.0.write(parse_params(params)?).await?;
                RpcReply::value(&true)
            }
            _ => Err(RpcError::UnknownMethod(method.into())),
        }
    }
}

fn client() -> Arc<RpcClient> {
    Arc::new(memory_client(Arc::new(Host(Tunnels::default()))))
}

fn carry(client: &Arc<RpcClient>, port: u16) -> Carry {
    let client = client.clone();
    Arc::new(move |socket| {
        let client = client.clone();
        Box::pin(async move {
            if let Ok(remote) = RemotePort::open(client, port).await {
                remote.pipe(socket).await;
            }
        })
    })
}

async fn bounded<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(20), future)
        .await
        .expect("the tunnel stalled")
}

/// The dev server owns its port on this machine too, so the forward has to
/// pick another one.
async fn forwarded(client: &Arc<RpcClient>, server: &TcpListener) -> PortForward {
    let port = server.local_addr().unwrap().port();
    let forward = PortForward::bind(port, carry(client, port)).await.unwrap();
    assert_ne!(forward.local_port(), port);
    forward
}

async fn connect(forward: &PortForward) -> TcpStream {
    TcpStream::connect(("127.0.0.1", forward.local_port()))
        .await
        .unwrap()
}

/// The test's own next connection, with its first byte. Others connect too:
/// checking whether a port is in use here sends nothing, and a Zuse running
/// on this computer asks each new server for `HEAD /`.
async fn visitor(server: &TcpListener) -> (TcpStream, u8) {
    loop {
        let (mut socket, _) = server.accept().await.unwrap();
        let mut first = [0];
        if socket.read_exact(&mut first).await.is_ok() && first != *b"H" {
            return (socket, first[0]);
        }
    }
}

fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 31 + i / 251) as u8).collect()
}

#[tokio::test]
async fn both_directions_arrive_whole_past_the_window() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = client();
    let forward = forwarded(&client, &server).await;
    let (sent, reply) = (pattern(3 << 20), pattern(8 << 20));
    let answer = reply.clone();
    let host = tokio::spawn(async move {
        let (mut socket, first) = visitor(&server).await;
        let mut request = vec![first];
        // Returns only when the browser's end of input is passed on.
        socket.read_to_end(&mut request).await.unwrap();
        socket.write_all(&answer).await.unwrap();
        request
    });
    let mut browser = connect(&forward).await;
    browser.write_all(&sent).await.unwrap();
    browser.shutdown().await.unwrap();
    let mut received = Vec::new();
    bounded(browser.read_to_end(&mut received)).await.unwrap();
    assert!(received == reply, "{} bytes arrived", received.len());
    assert!(bounded(host).await.unwrap() == sent);
}

#[tokio::test]
async fn a_server_that_stops_sending_still_receives() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = client();
    let forward = forwarded(&client, &server).await;
    let host = tokio::spawn(async move {
        let (mut socket, _) = visitor(&server).await;
        socket.write_all(b"ready").await.unwrap();
        socket.shutdown().await.unwrap();
        let mut received = Vec::new();
        socket.read_to_end(&mut received).await.unwrap();
        received
    });
    let mut browser = connect(&forward).await;
    browser.write_all(b"x").await.unwrap();
    let mut reply = Vec::new();
    bounded(browser.read_to_end(&mut reply)).await.unwrap();
    assert_eq!(reply, b"ready");
    let sent = pattern(1 << 20);
    browser.write_all(&sent).await.unwrap();
    browser.shutdown().await.unwrap();
    assert!(bounded(host).await.unwrap() == sent);
}

#[tokio::test]
async fn a_stalled_page_does_not_stop_the_one_beside_it() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = client();
    let forward = forwarded(&client, &server).await;
    tokio::spawn(async move {
        loop {
            let (mut socket, request) = visitor(&server).await;
            tokio::spawn(async move {
                let reply = match request {
                    b'l' => pattern(64 << 20),
                    _ => b"ok".to_vec(),
                };
                let _ = socket.write_all(&reply).await;
            });
        }
    });
    // Asks for far more than every buffer holds and never reads it.
    let mut stalled = connect(&forward).await;
    stalled.write_all(b"l").await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut page = connect(&forward).await;
    page.write_all(b"s").await.unwrap();
    let mut reply = Vec::new();
    bounded(page.read_to_end(&mut reply)).await.unwrap();
    assert_eq!(reply, b"ok");
}

#[tokio::test]
async fn stopping_a_forward_closes_both_ends() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = client();
    let forward = forwarded(&client, &server).await;
    let mut browser = connect(&forward).await;
    browser.write_all(b"x").await.unwrap();
    let (mut socket, _) = bounded(visitor(&server)).await;
    let local = forward.local_port();
    drop(forward);
    // The page and the dev server both see the connection end.
    assert!(matches!(
        bounded(browser.read(&mut [0])).await,
        Ok(0) | Err(_)
    ));
    assert!(matches!(
        bounded(socket.read(&mut [0])).await,
        Ok(0) | Err(_)
    ));
    bounded(async {
        while TcpStream::connect(("127.0.0.1", local)).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}

#[tokio::test]
async fn a_free_port_keeps_its_number() {
    let free = {
        let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
        probe.local_addr().unwrap().port()
    };
    let forward = PortForward::bind(free, carry(&client(), free))
        .await
        .unwrap();
    assert_eq!(forward.local_port(), free);
}

#[tokio::test]
async fn a_chosen_port_is_used_or_refused_but_never_swapped() {
    let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = taken.local_addr().unwrap().port();
    let error = PortForward::bind_at(port, carry(&client(), port))
        .await
        .err()
        .unwrap();
    assert_eq!(error.kind(), std::io::ErrorKind::AddrInUse);

    let free = {
        let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
        probe.local_addr().unwrap().port()
    };
    let forward = PortForward::bind_at(free, carry(&client(), port))
        .await
        .unwrap();
    assert_eq!(forward.local_port(), free);
    let echo = tokio::spawn(async move {
        let (mut socket, first) = visitor(&taken).await;
        socket.write_all(&[first]).await.unwrap();
    });
    let mut socket = connect(&forward).await;
    socket.write_all(b"x").await.unwrap();
    let mut reply = [0];
    bounded(socket.read_exact(&mut reply)).await.unwrap();
    assert_eq!(&reply, b"x");
    echo.await.unwrap();
}

#[tokio::test]
async fn a_port_nothing_listens_on_says_so() {
    let free = {
        let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
        probe.local_addr().unwrap().port()
    };
    let error = RemotePort::open(client(), free).await.err().unwrap();
    assert_eq!(
        error.to_string(),
        format!("Nothing is listening on port {free}.")
    );
}
