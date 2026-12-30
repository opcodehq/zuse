use super::{
    relay::*,
    watching::{Step, Watching},
    *,
};
use crate::{
    auth::{Identity, Membership, Principal},
    gateway,
    routes::AppState,
    store::Store,
};
use axum::{body::Bytes, http::HeaderValue};
use futures::{SinkExt, StreamExt};
use std::{collections::BTreeMap, sync::Mutex, time::Duration};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
use zuse_protocol::shared_chats::*;

const STREAM: [u8; 8] = *b"stream-1";

fn frame(kind: Kind, stream: [u8; 8], seq: u64, len: usize) -> Bytes {
    let mut out = Header { kind, stream, seq }.encode().to_vec();
    out.resize(HEADER + len, seq as u8);
    out.into()
}
/// The computer sends a frame, as one connection.
fn sends(hub: &Arc<Hub>, share: Uuid, connection: u64, frame: Bytes) {
    match hub
        .memory
        .clone()
        .try_acquire_many_owned(frame.len() as u32)
    {
        Ok(memory) => hub.accept(share, connection, Held::new(frame, vec![memory])),
        Err(_) => hub.missed(share, connection),
    }
}
fn seqs(frames: &[Arc<Held>]) -> Vec<(Kind, u64)> {
    frames
        .iter()
        .map(|f| Header::decode(&f.bytes).unwrap())
        .map(|h| (h.kind, h.seq))
        .collect()
}
fn host(hub: &Arc<Hub>, share: Uuid, connection: u64) -> mpsc::UnboundedReceiver<ToHost> {
    let (tx, rx) = mpsc::unbounded_channel();
    hub.open(share, connection, tx);
    rx
}
fn pass(name: &str) -> Pass {
    let now = tokio::time::Instant::now();
    Pass {
        name: name.into(),
        admitted: now,
        until: now + Duration::from_secs(3600),
    }
}
fn watch(hub: &Arc<Hub>, share: Uuid, saved: Option<Saved>) -> Option<Viewer> {
    hub.watch(share, saved, pass("Ada"))
}
fn told(rx: &mut mpsc::UnboundedReceiver<ToHost>) -> Vec<ToHost> {
    std::iter::from_fn(|| rx.try_recv().ok()).collect()
}

#[tokio::test(start_paused = true)]
async fn each_viewer_gets_only_what_it_is_missing() {
    let hub = Arc::new(Hub::default());
    let share = Uuid::new_v4();
    let mut rx = host(&hub, share, 1);
    let mut first = watch(&hub, share, None).unwrap();
    assert_eq!(
        told(&mut rx).last(),
        Some(&ToHost::Viewers {
            share,
            names: vec!["Ada".into()],
            live: true
        })
    );
    sends(&hub, share, 1, frame(Kind::Snapshot, STREAM, 5, 1000));
    sends(&hub, share, 1, frame(Kind::Delta, STREAM, 6, 10));
    let next = first.next(None);
    assert_eq!(seqs(&next.frames), [(Kind::Snapshot, 5), (Kind::Delta, 6)]);
    sends(&hub, share, 1, frame(Kind::Delta, STREAM, 7, 10));
    let next = first.next(next.place);
    assert_eq!(seqs(&next.frames), [(Kind::Delta, 7)]);
    // The computer replaces the log with a snapshot of the same moment. Who
    // kept up isn't sent the chat again; someone new gets just the snapshot.
    sends(&hub, share, 1, frame(Kind::Snapshot, STREAM, 7, 1010));
    let caught_up = first.next(next.place);
    assert!(caught_up.frames.is_empty());
    let mut second = watch(&hub, share, None).unwrap();
    assert_eq!(seqs(&second.next(None).frames), [(Kind::Snapshot, 7)]);
    // Back after a dropped connection, a few changes behind.
    sends(&hub, share, 1, frame(Kind::Delta, STREAM, 8, 10));
    sends(&hub, share, 1, frame(Kind::Delta, STREAM, 9, 10));
    drop(first);
    let mut back = watch(&hub, share, None).unwrap();
    assert_eq!(
        seqs(&back.next(Some((STREAM, 8))).frames),
        [(Kind::Delta, 9)]
    );
    // A restarted computer numbers from the start under another stream.
    sends(&hub, share, 1, frame(Kind::Snapshot, *b"stream-2", 8, 10));
    assert_eq!(
        seqs(&back.next(Some((STREAM, 9))).frames),
        [(Kind::Snapshot, 8)]
    );
}

#[tokio::test(start_paused = true)]
async fn a_gap_or_a_long_log_asks_for_a_new_snapshot() {
    let hub = Arc::new(Hub::default());
    let share = Uuid::new_v4();
    let mut rx = host(&hub, share, 1);
    let mut viewer = watch(&hub, share, None).unwrap();
    sends(&hub, share, 1, frame(Kind::Snapshot, STREAM, 1, 10));
    told(&mut rx);
    sends(&hub, share, 1, frame(Kind::Delta, STREAM, 3, 10));
    assert_eq!(told(&mut rx), [ToHost::Refresh { share }]);
    assert!(viewer.next(None).log.is_none());
    sends(&hub, share, 1, frame(Kind::Snapshot, STREAM, 3, 10));
    for seq in 4..12 {
        sends(&hub, share, 1, frame(Kind::Delta, STREAM, seq, 100 * 1024));
    }
    // Asked for once, however many more changes arrive, and not right after
    // the last time.
    assert_eq!(told(&mut rx), []);
    tokio::time::sleep(Duration::from_secs(11)).await;
    assert_eq!(told(&mut rx), [ToHost::Refresh { share }]);
    assert_eq!(viewer.next(None).frames.len(), 9);
}

#[tokio::test(start_paused = true)]
async fn a_quiet_link_holds_nothing_and_stopping_reaches_everyone() {
    let hub = Arc::new(Hub::default());
    let share = Uuid::new_v4();
    let mut rx = host(&hub, share, 1);
    let viewer = watch(&hub, share, None).unwrap();
    sends(&hub, share, 1, frame(Kind::Snapshot, STREAM, 1, 10));
    drop(viewer);
    told(&mut rx);
    // A reload within the minute finds the chat still there.
    tokio::time::sleep(Duration::from_secs(30)).await;
    let mut viewer = watch(&hub, share, None).unwrap();
    assert!(viewer.next(None).log.is_some());
    drop(viewer);
    told(&mut rx);
    tokio::time::sleep(Duration::from_secs(61)).await;
    assert_eq!(
        told(&mut rx),
        [ToHost::Viewers {
            share,
            names: vec![],
            live: false
        }]
    );
    let mut viewer = watch(&hub, share, None).unwrap();
    assert!(viewer.next(None).log.is_none());
    hub.end(share);
    assert_eq!(viewer.over(), Some(Over::Said(ToViewer::Ended)));
    assert_eq!(told(&mut rx).last(), Some(&ToHost::Ended { share }));
    drop(viewer);
    hub.close(share, 1);
    assert_eq!(hub.rooms(), 0);
}

#[tokio::test(start_paused = true)]
async fn only_the_newest_connection_of_a_computer_is_heard() {
    let hub = Arc::new(Hub::default());
    let share = Uuid::new_v4();
    let _old = host(&hub, share, 1);
    let _new = host(&hub, share, 2);
    let _late = host(&hub, share, 1);
    let mut viewer = watch(&hub, share, None).unwrap();
    sends(&hub, share, 1, frame(Kind::Snapshot, STREAM, 1, 10));
    assert!(viewer.next(None).log.is_none());
    hub.close(share, 1);
    assert!(viewer.next(None).online);
    sends(&hub, share, 2, frame(Kind::Snapshot, STREAM, 1, 10));
    assert!(viewer.next(None).current);
    hub.close(share, 2);
    let next = viewer.next(None);
    assert!(!next.online && !next.current && next.log.is_some());
    // Back, but what is here is still from before.
    let _back = host(&hub, share, 3);
    let next = viewer.next(None);
    assert!(next.online && !next.current);
    sends(&hub, share, 3, frame(Kind::Snapshot, *b"stream-2", 1, 10));
    assert!(viewer.next(None).current);
}

#[tokio::test(start_paused = true)]
async fn memory_is_held_until_the_slowest_viewer_is_done_and_then_recovers() {
    let hub = Arc::new(Hub::with_memory(10_000));
    let share = Uuid::new_v4();
    let mut rx = host(&hub, share, 1);
    let mut viewer = watch(&hub, share, None).unwrap();
    sends(&hub, share, 1, frame(Kind::Snapshot, STREAM, 1, 6000));
    let slow = viewer.next(None);
    told(&mut rx);
    // The last one is still being sent, so there is no room for the next.
    sends(&hub, share, 1, frame(Kind::Snapshot, STREAM, 2, 6000));
    assert!(viewer.next(None).log.is_none());
    drop(slow);
    assert_eq!(told(&mut rx), [], "not asked for while memory is short");
    tokio::time::sleep(Duration::from_secs(11)).await;
    assert_eq!(told(&mut rx), [ToHost::Refresh { share }]);
    sends(&hub, share, 1, frame(Kind::Snapshot, STREAM, 2, 6000));
    assert!(viewer.next(None).log.is_some());
}

#[tokio::test(start_paused = true)]
async fn viewers_computers_and_daily_traffic_are_bounded() {
    let hub = Arc::new(Hub::default());
    let share = Uuid::new_v4();
    let mut rx = host(&hub, share, 1);
    let mut viewers: Vec<_> = (0..50).map(|_| watch(&hub, share, None).unwrap()).collect();
    assert!(watch(&hub, share, None).is_none());
    assert!(hub.count(share, 4_900_000_000));
    told(&mut rx);
    assert!(!hub.count(share, 100_000_000));
    assert_eq!(
        viewers[0].over(),
        Some(Over::Said(ToViewer::Busy)),
        "whoever is watching is told"
    );
    assert!(
        matches!(told(&mut rx)[..], [ToHost::Viewers { live: false, .. }]),
        "the computer stops sending"
    );
    drop(viewers);
    assert!(watch(&hub, share, None).is_none());
    assert!(watch(&hub, Uuid::new_v4(), None).is_some());

    let places: Vec<_> = (0..8).map(|_| hub.host("ada").unwrap()).collect();
    assert!(hub.host("ada").is_none() && hub.host("bob").is_some());
    // Connecting again doesn't give an account more memory while it still
    // holds some.
    let [budget, _] = hub.memory_for("ada");
    let held = budget.try_acquire_many_owned(1000).unwrap();
    drop(places);
    let left = hub.host("ada").unwrap().memory[0].available_permits();
    assert_eq!(left, 16 * 1024 * 1024 - 1000);
    drop(held);
}

#[tokio::test(start_paused = true)]
async fn whoever_is_let_in_while_a_link_is_stopped_is_turned_away() {
    let hub = Arc::new(Hub::default());
    let share = Uuid::new_v4();
    hub.end(share);
    assert_eq!(
        watch(&hub, share, None).unwrap().over(),
        Some(Over::Said(ToViewer::Ended))
    );
    let mut rx = host(&hub, share, 1);
    assert_eq!(told(&mut rx), [ToHost::Ended { share }]);
}

#[tokio::test(start_paused = true)]
async fn whoever_watches_is_let_in_again_after_a_change_and_not_past_the_end() {
    let hub = Arc::new(Hub::default());
    let share = Uuid::new_v4();
    // Checked just before the change, and let in just after it.
    let early = pass("Ada");
    tokio::time::sleep(Duration::from_millis(5)).await;
    hub.revise(share);
    let early = hub.watch(share, None, early).unwrap();
    assert_eq!(early.over(), Some(Over::Again));
    tokio::time::sleep(Duration::from_millis(5)).await;
    let mut viewer = watch(&hub, share, None).unwrap();
    assert_eq!(viewer.over(), None);
    tokio::time::timeout(Duration::from_secs(3700), viewer.changed())
        .await
        .expect("told when the link runs out");
    assert_eq!(viewer.over(), Some(Over::Said(ToViewer::Expired)));
}

/// Object storage in memory.
#[derive(Default)]
struct Memory(Mutex<BTreeMap<String, Vec<u8>>>);
#[async_trait::async_trait]
impl Objects for Memory {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, ApiError> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), ApiError> {
        self.0.lock().unwrap().insert(key.into(), bytes.into());
        Ok(())
    }
    fn supports_purge(&self) -> bool {
        true
    }
    async fn purge_prefix(&self, prefix: &str) -> Result<bool, ApiError> {
        let mut keys = self.0.lock().unwrap();
        let before = keys.len();
        keys.retain(|key, _| !key.starts_with(prefix));
        Ok(before == keys.len())
    }
    async fn delete_object(&self, key: &str) -> Result<(), ApiError> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

#[tokio::test(start_paused = true)]
async fn whoever_waits_for_the_kept_copy_gets_the_live_chat_if_that_comes_first() {
    /// Storage that never answers.
    struct Stuck;
    #[async_trait::async_trait]
    impl Objects for Stuck {
        async fn get(&self, _: &str) -> Result<Option<Vec<u8>>, ApiError> {
            std::future::pending().await
        }
        async fn put(&self, _: &str, _: &[u8]) -> Result<(), ApiError> {
            unreachable!()
        }
    }
    let kept = frame(Kind::Snapshot, STREAM, 3, 10);
    let objects = Arc::new(Memory::default());
    objects.put("copy", &kept).await.unwrap();
    let saved = Saved {
        key: "copy".into(),
        at: 7,
    };
    let (hub, share) = (Arc::new(Hub::default()), Uuid::new_v4());
    let watching = |share, objects: Arc<dyn Objects>, place| {
        let viewer = watch(&hub, share, Some(saved.clone())).unwrap();
        Watching::new(viewer, objects, "ada".into(), place)
    };
    let away = |as_of| ToViewer::State {
        online: false,
        current: false,
        as_of,
    };

    // The computer is away: what was kept, and from when.
    let mut first = watching(share, objects.clone(), None);
    assert!(matches!(first.next().await, Some(Step::Say(state)) if state == away(None)));
    assert!(matches!(first.next().await, Some(Step::Frame(copy)) if copy.bytes == kept));
    assert!(matches!(first.next().await, Some(Step::Say(state)) if state == away(Some(7))));
    // Whoever has something newer keeps it.
    let mut newer = watching(share, objects, Some((STREAM, 4)));
    assert!(matches!(newer.next().await, Some(Step::Say(_))));
    let nothing = tokio::time::timeout(Duration::from_secs(60), newer.next()).await;
    assert!(nothing.is_err());

    let share = Uuid::new_v4();
    let mut waiting = watching(share, Arc::new(Stuck), None);
    assert!(matches!(waiting.next().await, Some(Step::Say(_))));
    let _computer = host(&hub, share, 1);
    let live = frame(Kind::Snapshot, STREAM, 5, 10);
    let (next, ()) = tokio::join!(
        async {
            loop {
                match waiting.next().await {
                    Some(Step::Say(_)) => {}
                    step => break step,
                }
            }
        },
        async {
            tokio::time::sleep(Duration::from_secs(6)).await;
            sends(&hub, share, 1, live.clone());
        }
    );
    assert!(matches!(next, Some(Step::Frame(frame)) if frame.bytes == live));
    hub.end(share);
    assert!(!waiting.may_send(1));
    assert!(matches!(
        waiting.next().await,
        Some(Step::Over(Over::Said(ToViewer::Ended)))
    ));
}

struct People;
#[async_trait::async_trait]
impl Identity for People {
    async fn verify(&self, token: &str) -> Result<Principal, ApiError> {
        Ok(Principal {
            account_id: token.into(),
        })
    }
    async fn membership(&self, _: &str, _: &str) -> Result<Membership, ApiError> {
        Err(ApiError::forbidden("organization_access_denied"))
    }
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
async fn connect(origin: &str, path: &str, protocol: &str) -> Socket {
    connect_as(origin, path, protocol, "alice").await.unwrap()
}
async fn connect_as(origin: &str, path: &str, protocol: &str, account: &str) -> Option<Socket> {
    let mut request = format!("{}{path}", origin.replace("http", "ws"))
        .into_client_request()
        .unwrap();
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_str(protocol).unwrap(),
    );
    if !account.is_empty() {
        let bearer = format!("Bearer {account}").parse().unwrap();
        request.headers_mut().insert("Authorization", bearer);
    }
    Some(tokio_tungstenite::connect_async(request).await.ok()?.0)
}
async fn upload(socket: &mut Socket, op: Op, share: &Uuid, frame: &Bytes) {
    for piece in pieces(&envelope(op, share, frame)) {
        socket.send(Message::Binary(piece)).await.unwrap();
    }
}
async fn hear_frame(socket: &mut Socket) -> Bytes {
    let mut frame = Vec::new();
    loop {
        let message = hear(socket).await.into_data();
        let (more, piece) = open_piece(&message).unwrap();
        frame.extend_from_slice(piece);
        if !more {
            return frame.into();
        }
    }
}
async fn say(socket: &mut Socket, value: &impl serde::Serialize) {
    socket
        .send(Message::Text(serde_json::to_string(value).unwrap().into()))
        .await
        .unwrap();
}
/// The next message that isn't a ping.
async fn hear(socket: &mut Socket) -> Message {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(8), socket.next())
            .await
            .expect("a message in time")
            .expect("an open socket")
            .unwrap();
        if !matches!(message, Message::Ping(_) | Message::Pong(_)) {
            return message;
        }
    }
}
async fn hear_as<T: serde::de::DeserializeOwned>(socket: &mut Socket) -> T {
    match hear(socket).await {
        Message::Text(text) => serde_json::from_str(&text).unwrap(),
        other => panic!("{other:?}"),
    }
}
fn state(online: bool, current: bool) -> ToViewer {
    ToViewer::State {
        online,
        current,
        as_of: None,
    }
}
async fn view(origin: &str, share: Uuid, token: &str) -> Socket {
    view_as(origin, share, token, "", Some("Grace")).await
}
/// `account` is who is signed in to the web app.
async fn view_as(
    origin: &str,
    share: Uuid,
    token: &str,
    account: &str,
    name: Option<&str>,
) -> Socket {
    let path = format!("/v1/shared-chats/{share}/watch");
    let mut socket = connect_as(origin, &path, VIEW_PROTOCOL, account)
        .await
        .unwrap();
    say(
        &mut socket,
        &Hello {
            token: token.into(),
            have: None,
            name: name.map(str::to_owned),
        },
    )
    .await;
    socket
}
/// Someone's token is the name of their account here, and part of their address.
struct Web;
#[async_trait::async_trait]
impl Visitors for Web {
    async fn signed_in(&self, headers: &HeaderMap) -> Result<Option<VerifiedUser>, ApiError> {
        let account = headers.get("Authorization").and_then(|v| v.to_str().ok());
        Ok(account.map(|account| {
            let name = account.trim_start_matches("Bearer ").to_owned();
            let email = format!("{name}@example.com");
            VerifiedUser { name, email }
        }))
    }
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_link_shows_the_chat_live_then_the_kept_copy_until_it_is_stopped() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("localhost" | "127.0.0.1" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("shared_chats_{}", Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let options: sqlx::postgres::PgConnectOptions = url.parse().unwrap();
    let pool = PgPool::connect_with(options.options([("search_path", schema.as_str())]))
        .await
        .unwrap();
    for migration in [
        crate::account_deletion::MIGRATION,
        include_str!("../../migrations/0126_shared_chats.sql"),
    ] {
        sqlx::raw_sql(migration).execute(&pool).await.unwrap();
    }
    let objects = Arc::new(Memory::default());
    let shared = SharedChats::new(pool.clone(), objects.clone(), "https://app.example".into());
    let shared = Arc::new(shared.with_visitors(Some(Arc::new(Web))));
    let mut store = Store::from_pool(pool.clone());
    store.shared_chats = Some(shared.clone());
    let app = crate::routes::router(
        AppState {
            store,
            identity: Arc::new(People),
            organizations_enabled: false,
            runtime: None,
            gateway: Arc::new(gateway::Hub::default()),
        },
        vec![],
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let http = reqwest::Client::new();
    let share = Uuid::new_v4();
    let request = Create {
        id: share,
        view_hash: hash("view"),
        host_hash: hash("host"),
        hours: DEFAULT_HOURS,
        audience: Audience::Anyone,
    };
    let create = async |account: &str, request: &Create| {
        http.post(format!("{origin}/v1/shared-chats"))
            .bearer_auth(account)
            .json(request)
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    };
    // A repeated request is the same link; nobody else can take its id.
    assert_eq!(create("alice", &request).await, 200);
    assert_eq!(create("alice", &request).await, 200);
    assert_eq!(create("mallory", &request).await, 409);

    // A computer signs in to connect, and only its owner's can send.
    assert!(
        connect_as(&origin, HOST_PATH, HOST_PROTOCOL, "")
            .await
            .is_none()
    );
    let mut other = connect_as(&origin, HOST_PATH, HOST_PROTOCOL, "mallory")
        .await
        .unwrap();
    say(
        &mut other,
        &FromHost::Open {
            share,
            token: "host".into(),
        },
    )
    .await;
    assert_eq!(hear_as::<ToHost>(&mut other).await, ToHost::Ended { share });

    // The view token doesn't let anyone send, and a wrong one shows nothing.
    let mut computer = connect(&origin, HOST_PATH, HOST_PROTOCOL).await;
    let open = |token: &str| FromHost::Open {
        share,
        token: token.into(),
    };
    say(&mut computer, &open("view")).await;
    assert_eq!(
        hear_as::<ToHost>(&mut computer).await,
        ToHost::Ended { share }
    );
    for (id, token) in [(share, "host"), (Uuid::new_v4(), "view")] {
        let mut stranger = view(&origin, id, token).await;
        assert_eq!(hear_as::<ToViewer>(&mut stranger).await, ToViewer::Ended);
    }

    say(&mut computer, &open("host")).await;
    let viewers = |names: &[&str], live| ToHost::Viewers {
        share,
        names: names.iter().map(|name| (*name).to_owned()).collect(),
        live,
    };
    assert_eq!(hear_as::<ToHost>(&mut computer).await, viewers(&[], false));
    // Whoever has the link still says who they are first.
    let mut nameless = view_as(&origin, share, "view", "", Some(" ")).await;
    assert_eq!(hear_as::<ToViewer>(&mut nameless).await, ToViewer::Name);
    let mut viewer = view(&origin, share, "view").await;
    assert_eq!(
        hear_as::<ToHost>(&mut computer).await,
        viewers(&["Grace"], true)
    );
    assert_eq!(hear_as::<ToViewer>(&mut viewer).await, state(true, false));
    let snapshot = frame(Kind::Snapshot, STREAM, 1, 200_000);
    let delta = frame(Kind::Delta, STREAM, 2, 20);
    for frame in [&snapshot, &delta] {
        upload(&mut computer, Op::Live, &share, frame).await;
        assert_eq!(hear_frame(&mut viewer).await, *frame);
        if frame == &snapshot {
            assert_eq!(hear_as::<ToViewer>(&mut viewer).await, state(true, true));
        }
    }

    // Kept twice: the second copy replaces the first.
    let kept = frame(Kind::Snapshot, STREAM, 2, 2020);
    for copy in [&snapshot, &kept] {
        upload(&mut computer, Op::Save, &share, copy).await;
        assert_eq!(
            hear_as::<ToHost>(&mut computer).await,
            ToHost::Saved { share }
        );
        assert_eq!(objects.0.lock().unwrap().len(), 1);
    }

    // The computer goes to sleep. Who was watching keeps what they have.
    computer.close(None).await.unwrap();
    assert!(matches!(
        hear_as::<ToViewer>(&mut viewer).await,
        ToViewer::State {
            online: false,
            current: false,
            as_of: Some(_)
        }
    ));
    viewer.close(None).await.unwrap();
    // As after a restart: nothing is left in memory.
    shared.hub.forget(share);
    let mut later = view(&origin, share, "view").await;
    assert_eq!(hear_as::<ToViewer>(&mut later).await, state(false, false));
    assert_eq!(hear_frame(&mut later).await, kept);
    assert!(matches!(
        hear_as::<ToViewer>(&mut later).await,
        ToViewer::State {
            current: false,
            as_of: Some(_),
            ..
        }
    ));

    // For certain people now: whoever was watching has to come back, and gets
    // in only when signed in with an address that was added.
    let update = async |account: &str, update: Update| {
        http.patch(format!("{origin}/v1/shared-chats/{share}"))
            .bearer_auth(account)
            .json(&update)
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    };
    let people = Update {
        audience: Some(Audience::People {
            guests: vec![guest_hash(&share, " Bob@Example.com")],
        }),
        ..Default::default()
    };
    assert_eq!(update("mallory", people.clone()).await, 404);
    assert_eq!(update("alice", people).await, 200);
    let gone = tokio::time::timeout(Duration::from_secs(8), later.next()).await;
    assert!(matches!(
        gone,
        Ok(None | Some(Ok(Message::Close(_)) | Err(_)))
    ));
    let mut asked = async |account| {
        let mut socket = view_as(&origin, share, "view", account, Some("Bob")).await;
        hear_as::<ToViewer>(&mut socket).await
    };
    assert_eq!(asked("").await, ToViewer::SignIn);
    let email = "eve@example.com".to_owned();
    assert_eq!(asked("eve").await, ToViewer::NotInvited { email });
    assert_eq!(asked("bob").await, state(false, false));
    let nobody = Audience::People { guests: vec![] };
    let nobody = Update {
        audience: Some(nobody),
        ..Default::default()
    };
    assert_eq!(update("alice", nobody).await, 400);

    // It runs out, and works again once it is extended.
    sqlx::query("UPDATE zuse_rust_shared_chats SET expires_at=1")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(asked("bob").await, ToViewer::Expired);
    let anyone_again = Update {
        hours: Some(1),
        audience: Some(Audience::Anyone),
    };
    assert_eq!(update("alice", anyone_again).await, 200);
    let mut later = view(&origin, share, "view").await;
    assert_eq!(hear_as::<ToViewer>(&mut later).await, state(false, false));
    assert_eq!(hear_frame(&mut later).await, kept);
    assert!(matches!(
        hear_as::<ToViewer>(&mut later).await,
        ToViewer::State { as_of: Some(_), .. }
    ));

    // Only the person who shared can stop it. Then the link is dead, the copy
    // is gone and nothing is left of it.
    let stop = async |account: &str| {
        http.delete(format!("{origin}/v1/shared-chats/{share}"))
            .bearer_auth(account)
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    };
    assert_eq!(stop("mallory").await, 200);
    assert_eq!(objects.0.lock().unwrap().len(), 1);
    assert_eq!(stop("alice").await, 200);
    assert_eq!(hear_as::<ToViewer>(&mut later).await, ToViewer::Ended);
    let mut after = view(&origin, share, "view").await;
    assert_eq!(hear_as::<ToViewer>(&mut after).await, ToViewer::Ended);
    assert!(objects.0.lock().unwrap().is_empty());
    assert_eq!(stop("alice").await, 200);
    // A copy for a link that is gone from the database leaves nothing behind,
    // and none can start once the link has ended.
    let late = Uuid::new_v4();
    let (tx, _rx) = mpsc::unbounded_channel();
    shared.hub.open(late, 1, tx);
    let saving = shared.hub.begin_save(late, 1).unwrap();
    assert!(shared.hub.begin_save(late, 1).is_none(), "one at a time");
    assert!(shared.save(saving, &Held::new(kept, vec![])).await.is_err());
    assert!(objects.0.lock().unwrap().is_empty());
    shared.hub.end(late);
    assert!(shared.hub.begin_save(late, 1).is_none());

    for n in 0..MAX_SHARES {
        let request = Create {
            id: Uuid::new_v4(),
            ..request.clone()
        };
        assert_eq!(create("alice", &request).await, 200, "{n}");
    }
    let one_more = Create {
        id: Uuid::new_v4(),
        ..request.clone()
    };
    assert_eq!(create("alice", &one_more).await, 409);
    shared.stop_all("alice").await.unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM zuse_rust_shared_chats")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);

    server.abort();
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}
