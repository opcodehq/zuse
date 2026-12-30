//! One computer against a stand-in for the relay.
use super::*;
use futures::{SinkExt, StreamExt};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};
use zuse_model::{MessagePart, MessageRole, SessionMessageEntry, parts::MessageStatus};
use zuse_protocol::{
    HarnessId,
    shared_chats::{FromHost, Header, Kind, Op, ToHost, open_envelope, open_piece},
};

const CHAT: &str = "chat";
const DAY: i64 = 86_400_000;

#[derive(Default)]
struct Cloud {
    account: Mutex<Option<String>>,
    made: Mutex<Vec<Create>>,
    updated: Mutex<Vec<Update>>,
    stopped: Mutex<Vec<Uuid>>,
    unreachable: std::sync::atomic::AtomicBool,
    port: u16,
}
#[async_trait::async_trait]
impl Server for Cloud {
    fn account(&self) -> Option<String> {
        lock(&self.account).clone()
    }
    async fn create(&self, _: &str, request: Create) -> Result<Created> {
        self.reachable()?;
        lock(&self.made).push(request);
        Ok(Created {
            origin: "https://app.example".into(),
            expires_at: chrono::Utc::now().timestamp_millis() + DAY,
        })
    }
    async fn update(&self, _: &str, _: Uuid, update: Update) -> Result<Updated> {
        self.reachable()?;
        lock(&self.updated).push(update);
        // Runs out right away, as if a day had passed.
        Ok(Updated {
            expires_at: chrono::Utc::now().timestamp_millis() + 300,
        })
    }
    async fn stop(&self, _: &str, share: Uuid) -> Result<()> {
        self.reachable()?;
        lock(&self.stopped).push(share);
        Ok(())
    }
    async fn connect(&self, _: &str) -> Result<Request<()>> {
        let url = format!("ws://127.0.0.1:{}{HOST_PATH}", self.port);
        let mut request = url.into_client_request()?;
        request
            .headers_mut()
            .insert("Sec-WebSocket-Protocol", HOST_PROTOCOL.parse()?);
        Ok(request)
    }
}
impl Cloud {
    fn reachable(&self) -> Result<()> {
        let down = self.unreachable.load(std::sync::atomic::Ordering::Acquire);
        anyhow::ensure!(!down, "offline");
        Ok(())
    }
    fn set_unreachable(&self, down: bool) {
        self.unreachable
            .store(down, std::sync::atomic::Ordering::Release);
    }
}

type Relay = WebSocketStream<TcpStream>;
async fn next(relay: &mut Relay) -> Message {
    tokio::time::timeout(Duration::from_secs(10), relay.next())
        .await
        .expect("a message in time")
        .expect("an open connection")
        .unwrap()
}
async fn heard(relay: &mut Relay) -> FromHost {
    serde_json::from_str(next(relay).await.to_text().unwrap()).unwrap()
}
async fn frame(relay: &mut Relay, opened: &seal::Sealer) -> (Op, Header, Value) {
    let piece = next(relay).await.into_data();
    let (more, message) = open_piece(&piece).unwrap();
    assert!(!more, "a short chat fits one piece");
    let (op, _, at) = open_envelope(message).unwrap();
    let (header, body) = opened.open(&message[at..]).unwrap();
    (op, header, body)
}
async fn tell(relay: &mut Relay, message: ToHost) {
    relay
        .send(Message::Text(serde_json::to_string(&message).unwrap()))
        .await
        .unwrap();
}
fn message(id: &str, text: &str, status: MessageStatus) -> SessionMessageEntry {
    SessionMessageEntry {
        id: id.into(),
        role: MessageRole::Assistant,
        parts: vec![MessagePart::Text {
            id: "t".into(),
            text: text.into(),
        }],
        created_at: 1,
        device_id: "d".into(),
        status: Some(status),
        continuation_of: None,
        duration_ms: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shared_chat_is_kept_sent_while_watched_and_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let core = crate::EngineCore::assemble(
        dir.path(),
        Arc::new(crate::HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    core.workspace
        .create_chat(CHAT, None, Some(&core.device_id), None, None)
        .unwrap();
    core.workspace.rename_chat(CHAT, "Fix the login").unwrap();
    let write = |entry: SessionMessageEntry| {
        let handle = core.doc_host.open(CHAT).unwrap();
        handle.doc().push_message(&entry).unwrap();
    };
    write(message("one", "Hello", MessageStatus::Complete));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cloud = Arc::new(Cloud {
        port: listener.local_addr().unwrap().port(),
        ..Default::default()
    });
    let shared = &core.shared_chats;
    shared.start(cloud.clone(), std::future::ready(()));
    let call = async |method: &str| -> Result<ShareStatus> {
        let value = shared.handle(method, json!({"chatId":CHAT})).await?;
        Ok(serde_json::from_value(value)?)
    };

    // Not signed in, then offline: no link, and nothing left behind.
    assert!(call(methods::SHARE_CHAT_LINK).await.is_err());
    *lock(&cloud.account) = Some("ada".into());
    cloud.set_unreachable(true);
    assert!(call(methods::SHARE_CHAT_LINK).await.is_err());
    assert_eq!(call(methods::CHAT_LINK_STATUS).await.unwrap().share, None);
    cloud.set_unreachable(false);

    let url = call(methods::SHARE_CHAT_LINK)
        .await
        .unwrap()
        .share
        .unwrap()
        .url;
    let again = call(methods::SHARE_CHAT_LINK)
        .await
        .unwrap()
        .share
        .unwrap()
        .url;
    assert_eq!(url, again, "one link for each chat");
    // The attempt whose answer never came is made sure of first.
    assert!(!lock(&cloud.stopped).is_empty());
    let (address, secret) = url.split_once('#').unwrap();
    let id: Uuid = address
        .strip_prefix("https://app.example/j/")
        .unwrap()
        .parse()
        .unwrap();
    let made = lock(&cloud.made).pop().unwrap();
    assert_eq!(made.id, id);
    assert_eq!(made.view_hash, hash(&seal::view_token(secret).unwrap()));
    assert!(!serde_json::to_string(&made).unwrap().contains(secret));

    // Another test's client may still be calling a port it used before.
    let mut relay = loop {
        let (socket, _) = listener.accept().await.unwrap();
        let accepted = tokio_tungstenite::accept_hdr_async(
            socket,
            |_: &tokio_tungstenite::tungstenite::handshake::server::Request,
             mut response: tokio_tungstenite::tungstenite::handshake::server::Response| {
                response.headers_mut().insert(
                    "Sec-WebSocket-Protocol",
                    zuse_protocol::shared_chats::HOST_PROTOCOL.parse().unwrap(),
                );
                Ok(response)
            },
        )
        .await;
        if let Ok(relay) = accepted {
            break relay;
        }
    };
    let FromHost::Open { share, token } = heard(&mut relay).await else {
        panic!("the share is opened first")
    };
    assert_eq!((share, hash(&token)), (id, made.host_hash));
    let opened = seal::Sealer::new(id, secret).unwrap();

    // Nobody is watching: one copy to keep, and nothing else.
    let (op, header, body) = frame(&mut relay, &opened).await;
    assert_eq!((op, header.kind), (Op::Save, Kind::Snapshot));
    assert_eq!(body["chat"]["title"], "Fix the login");
    assert_eq!(body["reset"][0]["parts"][0]["text"], "Hello");
    tell(&mut relay, ToHost::Saved { share }).await;

    // Someone opens the link and gets the chat, then only what is added.
    let viewers = ToHost::Viewers {
        share,
        names: vec!["Grace".into()],
        live: true,
    };
    tell(&mut relay, viewers).await;
    let (op, first, _) = frame(&mut relay, &opened).await;
    assert_eq!((op, first.kind), (Op::Live, Kind::Snapshot));
    write(message("two", "Hello there", MessageStatus::Streaming));
    let (op, header, body) = frame(&mut relay, &opened).await;
    assert_eq!(body["upsert"][0]["entry"]["id"], "two");
    assert_eq!(
        (op, header.kind, header.seq),
        (Op::Live, Kind::Delta, first.seq + 1)
    );
    let status = call(methods::CHAT_LINK_STATUS)
        .await
        .unwrap()
        .share
        .unwrap();
    assert!(status.connected && status.watching == ["Grace"] && !status.stopping);
    // The relay lost its copy: a whole one, of the same moment.
    tell(&mut relay, ToHost::Refresh { share }).await;
    let (_, whole, body) = frame(&mut relay, &opened).await;
    assert_eq!((whole.kind, whole.seq), (Kind::Snapshot, header.seq));
    assert_eq!(body["reset"][1]["parts"][0]["text"], "Hello there");

    // For one person now. The address stays here, and a link that runs out
    // closes but is still the chat's.
    let only = |guest: &str| json!({"chatId":CHAT,"audience":{"type":"people","guests":[guest]}});
    let set = async |params| shared.handle(methods::SHARE_CHAT_LINK, params).await;
    assert!(set(only("not an address")).await.is_err());
    let status: ShareStatus =
        serde_json::from_value(set(only("Bob@x.org")).await.unwrap()).unwrap();
    let guests = vec!["Bob@x.org".to_owned()];
    let status = status.share.unwrap();
    assert_eq!(
        (status.audience, status.url),
        (Audience::People { guests }, url)
    );
    let sent = serde_json::to_string(&*lock(&cloud.updated)).unwrap();
    assert!(sent.contains(&guest_hash(&share, "bob@x.org")) && !sent.contains("x.org"));
    assert_eq!(heard(&mut relay).await, FromHost::Close { share });
    let status = call(methods::CHAT_LINK_STATUS)
        .await
        .unwrap()
        .share
        .unwrap();
    assert!(!status.connected && !status.stopping);

    // Stopping ends it here at once, even while the server can't be reached.
    cloud.set_unreachable(true);
    let status = call(methods::STOP_CHAT_LINK).await.unwrap().share.unwrap();
    assert!(status.stopping);
    cloud.set_unreachable(false);
    assert_eq!(call(methods::STOP_CHAT_LINK).await.unwrap().share, None);
    assert_eq!(lock(&cloud.stopped).last(), Some(&id));

    // A chat that moves to another computer leaves no link behind here.
    call(methods::SHARE_CHAT_LINK).await.unwrap();
    core.workspace.set_chat_host(CHAT, "elsewhere").unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while call(methods::CHAT_LINK_STATUS)
            .await
            .unwrap()
            .share
            .is_some()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert!(call(methods::SHARE_CHAT_LINK).await.is_err());
    shared.shutdown().await;
}
