use super::*;
use serde_json::json;
use std::collections::{HashSet, VecDeque};
use zuse_protocol::messages::{Content, Intent, Receipt, Submit as Message};

/// What the fake server does with the next submit.
#[derive(Clone)]
enum Next {
    /// Never answers.
    Hang,
    /// Does not take it and does not answer.
    Lost,
    /// Takes it and does not answer.
    TakenUnanswered,
    Refuse(RefusalReason),
}
/// A server that keeps messages by id as the contract says, and misbehaves
/// only as scripted. Past the script it takes every submit.
#[derive(Default)]
struct Fake {
    script: Mutex<VecDeque<Next>>,
    /// While set, no submit is taken or answered.
    silent: std::sync::atomic::AtomicBool,
    /// Every submit as it arrived: its id and its bytes.
    sent: Mutex<Vec<(String, String)>>,
    accepted: Mutex<Vec<String>>,
    /// Reads asked, and whether they are refused: the conversation is gone.
    reads: std::sync::atomic::AtomicUsize,
    gone: std::sync::atomic::AtomicBool,
    cancelled: Mutex<HashSet<String>>,
    started: Mutex<HashSet<String>>,
    acts: Mutex<Vec<String>>,
    /// Every Stop asked for, and how many go unanswered first.
    stops: Mutex<Vec<String>>,
    lost_stops: std::sync::atomic::AtomicUsize,
    uploads: Mutex<Vec<String>>,
    /// The app is signed in to another account than the messages are for.
    closed: std::sync::atomic::AtomicBool,
    /// Uploads that fail before one works; `None` hangs.
    upload_script: Mutex<VecDeque<Option<UploadFailed>>>,
}
impl Fake {
    fn new(script: Vec<Next>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into()),
            ..Self::default()
        })
    }
    fn sent(&self) -> Vec<String> {
        let sent = self.sent.lock().unwrap();
        sent.iter().map(|(id, _)| id.clone()).collect()
    }
    fn accepted(&self) -> Vec<String> {
        self.accepted.lock().unwrap().clone()
    }
    fn receipt(&self, id: &str) -> Answer {
        let state = if self.cancelled.lock().unwrap().contains(id) {
            MessageState::Cancelled
        } else if self.started.lock().unwrap().contains(id) {
            MessageState::Started
        } else {
            MessageState::Accepted
        };
        Answer::Receipt(Receipt {
            message_id: id.to_owned(),
            state,
            held_reason: None,
            attempt: 1,
            revision: 1,
            reference: None,
            settings_kept: None,
        })
    }
    fn take(&self, id: &str) {
        let cancelled = self.cancelled.lock().unwrap().contains(id);
        let mut accepted = self.accepted.lock().unwrap();
        if !cancelled && !accepted.iter().any(|known| known == id) {
            accepted.push(id.to_owned());
        }
    }
}
#[async_trait]
impl Server for Fake {
    fn open(&self, _: &Conversation) -> bool {
        !self.closed.load(Ordering::SeqCst)
    }
    async fn submit(&self, _: &Conversation, body: &str) -> Answer {
        let message: Message = serde_json::from_str(body).unwrap();
        let id = message.message_id;
        self.sent
            .lock()
            .unwrap()
            .push((id.clone(), body.to_owned()));
        if self.silent.load(std::sync::atomic::Ordering::SeqCst) {
            return Answer::None;
        }
        let next = self.script.lock().unwrap().pop_front();
        match next {
            Some(Next::Hang) => std::future::pending().await,
            Some(Next::Lost) => Answer::None,
            Some(Next::TakenUnanswered) => {
                self.take(&id);
                Answer::None
            }
            Some(Next::Refuse(reason)) => Answer::Refused(Refusal {
                reason,
                code: "cloud_task_refused".into(),
                reference: None,
                missing: vec![],
            }),
            None => {
                self.take(&id);
                self.receipt(&id)
            }
        }
    }
    async fn act(&self, _: &Conversation, message: &str, body: &str) -> Answer {
        assert_eq!(body, r#"{"verb":"cancel"}"#);
        self.acts.lock().unwrap().push(message.to_owned());
        if !self.started.lock().unwrap().contains(message) {
            self.cancelled.lock().unwrap().insert(message.to_owned());
        }
        self.receipt(message)
    }
    async fn stop(&self, _: &Conversation, message: &str) -> bool {
        let mut stops = self.stops.lock().unwrap();
        stops.push(message.to_owned());
        stops.len() > self.lost_stops.load(Ordering::SeqCst)
    }
    async fn read(&self, to: &Conversation, _: &ReadQuery) -> Option<Result<Records, Refusal>> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if self.gone.load(Ordering::SeqCst) {
            return Some(Err(Refusal {
                reason: RefusalReason::ConversationUnavailable,
                code: "cloud_task_session_not_registered".into(),
                reference: None,
                missing: vec![],
            }));
        }
        let records: Vec<_> = self
            .accepted()
            .iter()
            .map(|id| {
                json!({"messageId":id,"sessionId":to.session_id,"state":"accepted","attempt":1,
                    "revision":1,"acceptedAt":1,"input":{"text":id}})
            })
            .collect();
        let settings = json!({"sessionId":to.session_id,"revision":1});
        serde_json::from_value(
            json!({"records":records,"revision":1,"more":false,"settings":settings}),
        )
        .ok()
        .map(Ok)
    }
    async fn upload(
        &self,
        _: &Conversation,
        _: &str,
        _: &str,
        file: &LocalFile,
        sent: &std::sync::atomic::AtomicU64,
    ) -> Result<Placed, UploadFailed> {
        let bytes = std::fs::read(&file.path).expect("the row's own copy of the file");
        sent.store(bytes.len() as u64 / 2, Ordering::Relaxed);
        self.uploads.lock().unwrap().push(file.name.clone());
        let next = self.upload_script.lock().unwrap().pop_front();
        match next {
            Some(None) => std::future::pending().await,
            Some(Some(failed)) => Err(failed),
            None => Ok(Placed::Held(zuse_protocol::cloud_assets::Asset {
                asset_id: format!("asset-{}", file.name),
                mime_type: file.mime_type.clone(),
                original_name: file.name.clone(),
                size_bytes: bytes.len(),
                sha256: String::new(),
            })),
        }
    }
}

fn conversation(session: &str) -> Conversation {
    Conversation {
        account_id: "user_1".into(),
        organization_id: None,
        workspace_id: "ws-1".into(),
        session_id: session.into(),
    }
}
fn message(id: &str) -> Send {
    Send {
        conversation: conversation("s1"),
        submit: Message {
            message_id: id.into(),
            content: Content::text(format!("Message {id}")),
            settings: None,
            intent: Intent::Run,
        },
        files: vec![],
    }
}
fn fast() -> Timing {
    Timing {
        attempt: Duration::from_millis(200),
        backoff: vec![Duration::from_millis(10), Duration::from_millis(20)],
        offline: Duration::from_millis(20),
    }
}
/// A device: its store and its folder of files, across restarts.
struct Device {
    dir: tempfile::TempDir,
}
impl Device {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }
    fn start(&self, server: Arc<Fake>) -> Submit {
        let store = Arc::new(DocsStore::open(&self.dir.path().join("store")).unwrap());
        let disk = Disk {
            store: Some(store),
            files: Some(self.dir.path().join("outbox")),
        };
        Submit::new(server, disk, fast())
    }
    fn file(&self, name: &str, bytes: &[u8]) -> LocalFile {
        let path = self.dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        LocalFile {
            name: name.into(),
            mime_type: "application/octet-stream".into(),
            path: path.to_string_lossy().into_owned(),
            upload_id: None,
        }
    }
}
/// Stop a client the hard way and wait until its tasks let go of the store.
async fn kill(submit: Submit) {
    let inner = Arc::downgrade(&submit.0);
    drop(submit);
    while inner.strong_count() > 0 {
        tokio::task::yield_now().await;
    }
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}
async fn rows(submit: &Submit, session: &str) -> Vec<Row> {
    submit
        .watch(&conversation(session))
        .next()
        .await
        .unwrap()
        .sending
}
/// Wait until the conversation's rows are as `wanted` says.
async fn until(submit: &Submit, session: &str, wanted: impl Fn(&[Row]) -> bool) -> Vec<Row> {
    let mut watch = submit.watch(&conversation(session));
    let found = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let watched = watch.next().await.unwrap();
            if wanted(&watched.sending) {
                return watched.sending;
            }
        }
    });
    found.await.expect("the outbox got there")
}
fn state(rows: &[Row], id: &str) -> Option<RowState> {
    let row = rows.iter().find(|row| row.submit.message_id == id);
    row.map(|row| row.state.clone())
}

/// I3: however long nobody answers, the message stays a message under its
/// one id and every attempt is the same bytes.
#[tokio::test(start_paused = true)]
async fn an_unanswered_message_never_becomes_a_draft_or_another_message() {
    let server = Fake::new(vec![]);
    server
        .silent
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let device = Device::new();
    let submit = device.start(server.clone());
    submit.send(message("m1")).await.unwrap();
    // An hour, and a restart in the middle of it.
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(
            state(&rows(&submit, "s1").await, "m1"),
            Some(RowState::Sending)
        );
    }
    kill(submit).await;
    let submit = device.start(server.clone());
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(
            state(&rows(&submit, "s1").await, "m1"),
            Some(RowState::Sending)
        );
    }
    assert!(server.sent().len() > 1_000);
    server
        .silent
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let sent = server.sent.lock().unwrap().clone();
    assert!(sent.iter().all(|attempt| attempt == &sent[0]), "same bytes");
    assert_eq!(sent[0].0, "m1");
    // The answer, whenever it comes, ends it as the server's.
    until(&submit, "s1", |rows| rows.is_empty()).await;
    assert_eq!(server.accepted(), ["m1"]);
}

/// A request that hangs is given up after the attempt's time and sent again.
#[tokio::test(start_paused = true)]
async fn a_request_without_an_answer_in_time_is_sent_again() {
    let server = Fake::new(vec![Next::Hang, Next::TakenUnanswered]);
    let submit = Device::new().start(server.clone());
    submit.send(message("m1")).await.unwrap();
    until(&submit, "s1", |rows| rows.is_empty()).await;
    assert_eq!(server.sent(), ["m1", "m1", "m1"]);
    assert_eq!(server.accepted(), ["m1"]);
}

/// A refused read is final: it is said once, with what was read before, and
/// nothing asks again by itself. The next message sent does.
#[tokio::test(start_paused = true)]
async fn a_refused_read_is_said_and_not_asked_again() {
    let server = Fake::new(vec![]);
    let submit = Device::new().start(server.clone());
    submit.send(message("m1")).await.unwrap();
    let mut watch = submit.watch(&conversation("s1"));
    while watch.next().await.unwrap().records.is_empty() {}
    drop(watch);
    server.gone.store(true, Ordering::SeqCst);
    let mut watch = submit.watch(&conversation("s1"));
    let refused = async {
        loop {
            let said = watch.next().await.unwrap();
            if said.refusal.is_some() {
                return said;
            }
        }
    };
    let said = tokio::time::timeout(Duration::from_secs(60), refused)
        .await
        .expect("the refusal is said");
    let reason = said.refusal.unwrap().reason;
    assert_eq!(reason, RefusalReason::ConversationUnavailable);
    assert_eq!(said.records.len(), 1, "what was read stays");
    let asked = server.reads.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_secs(3600)).await;
    assert_eq!(server.reads.load(Ordering::SeqCst), asked);
    // It is back.
    server.gone.store(false, Ordering::SeqCst);
    submit.send(message("m2")).await.unwrap();
    loop {
        let said = watch.next().await.unwrap();
        if said.records.len() == 2 {
            assert!(said.refusal.is_none());
            break;
        }
    }
}

/// What an earlier run left goes out from the moment the engine is served,
/// before any view of a chat asks for it.
#[tokio::test]
async fn the_outbox_starts_with_the_engines_first_connection() {
    let dir = tempfile::tempdir().unwrap();
    let registry = Arc::new(crate::HarnessRegistry::new());
    let mock = zuse_protocol::HarnessId::Mock;
    let core = crate::EngineCore::assemble(dir.path(), registry, mock, None).unwrap();
    assert!(!core.submit.started());
    let _served = core.rpc_service();
    assert!(core.submit.started(), "nothing was asked of it yet");
}

/// A Stop for a message this device still holds never reaches the server,
/// which would stop whatever runs for an id it doesn't know (MSG-48).
#[tokio::test]
async fn a_stop_for_a_message_still_here_stays_here() {
    use zuse_protocol::methods;
    use zuse_rpc::{RpcReply, RpcService as _};
    let dir = tempfile::tempdir().unwrap();
    let registry = Arc::new(crate::HarnessRegistry::new());
    let mock = zuse_protocol::HarnessId::Mock;
    let core = crate::EngineCore::assemble(dir.path(), registry, mock, None).unwrap();
    let signed_out = crate::auth::AuthConfig::new("http://127.0.0.1:9", dir.path());
    core.set_auth(crate::auth::Auth::new(signed_out));
    let service = core.rpc_service();
    service
        .handle(methods::OUTBOX_SEND, json!(message("m1")))
        .await
        .unwrap();
    let stop = async |id: &str| {
        let action = json!({"type":"submit","messageId":id,"payload":{"kind":"interrupt"}});
        let request = json!({"commandId":"stop-1","sessionId":"s1","action":action});
        let params = json!({"workspaceId":"ws-1","expectedAccountId":"user_1","request":request});
        match service.handle(methods::CLOUD_TASK_COMMAND, params).await {
            Ok(RpcReply::Value(reply)) => reply["outbox"] == true,
            _ => false,
        }
    };
    assert!(stop("m1").await);
    let submit = core.submit.submit.get().unwrap();
    let row = submit.row(&conversation("s1"), "m1").expect("still here");
    assert!(row.cancelling);
    // Another message, and a Stop that names none, are the server's.
    assert!(!stop("m2").await);
    assert!(!stop("stop-1").await);
}

/// I2, I11: quit at any point between Send and the receipt, start again, and
/// the message is the server's exactly once.
#[tokio::test]
async fn a_quit_at_any_step_ends_with_exactly_one_record() {
    // Each step: what the server does, and how many uploads and requests it
    // has seen when the client is killed.
    let steps: [(&str, Vec<Next>, bool, usize, usize); 4] = [
        ("before anything was sent", vec![], false, 0, 0),
        ("while its file uploads", vec![], true, 1, 0),
        (
            "while the request is on its way",
            vec![Next::Hang],
            false,
            1,
            1,
        ),
        (
            "after the server took it, before its answer",
            vec![Next::TakenUnanswered, Next::Hang],
            false,
            1,
            2,
        ),
    ];
    for (step, script, mid_upload, uploads, requests) in steps {
        let server = Fake::new(script);
        if mid_upload {
            server.upload_script.lock().unwrap().push_back(None);
        }
        let device = Device::new();
        let submit = device.start(server.clone());
        let mut send = message("m1");
        send.files = vec![device.file("shot.png", b"png")];
        // The app's copy may go the moment the row is saved.
        let original = send.files[0].path.clone();
        submit.send(send).await.unwrap();
        std::fs::remove_file(original).unwrap();
        while server.uploads.lock().unwrap().len() < uploads || server.sent().len() < requests {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        kill(submit).await;
        let submit = device.start(server.clone());
        until(&submit, "s1", |rows| rows.is_empty()).await;
        assert_eq!(server.accepted(), ["m1"], "{step}");
        let sent = server.sent.lock().unwrap().clone();
        assert!(sent.iter().all(|attempt| attempt == &sent[0]), "{step}");
        let body: Message = serde_json::from_str(&sent[0].1).unwrap();
        assert_eq!(
            body.content.attachments[0].original_name, "shot.png",
            "{step}"
        );
        // The upload that was cut off may happen once more; no other does.
        let uploaded = server.uploads.lock().unwrap().len();
        assert!(
            uploaded == 1 || (requests == 0 && uploaded == 2),
            "{step}: {uploaded}"
        );
        // Nothing of it is left on this device.
        assert!(!device.dir.path().join("outbox").join(digest("m1")).exists());
        kill(submit).await;
        assert!(rows(&device.start(server), "s1").await.is_empty(), "{step}");
    }
}

/// I5: three messages written quickly while nothing answers arrive in the
/// order they were sent, each only after the one before it was answered.
#[tokio::test]
async fn messages_of_a_conversation_arrive_in_the_order_they_were_sent() {
    let server = Fake::new(vec![
        Next::Lost,
        Next::Lost,
        Next::TakenUnanswered,
        Next::Lost,
    ]);
    let device = Device::new();
    let submit = device.start(server.clone());
    for id in ["a", "b", "c"] {
        submit.send(message(id)).await.unwrap();
    }
    // And across a restart in the middle.
    while server.sent().len() < 2 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    kill(submit).await;
    let submit = device.start(server.clone());
    until(&submit, "s1", |rows| rows.is_empty()).await;
    assert_eq!(server.accepted(), ["a", "b", "c"]);
    let sent = server.sent();
    let first_b = sent.iter().position(|id| id == "b").unwrap();
    assert!(sent[..first_b].iter().all(|id| id == "a"));
    assert!(sent[first_b..].iter().all(|id| id != "a"));
}

/// A switch of chat or computer mid-send changes nothing: every
/// conversation has its own lane, and none waits for another.
#[tokio::test]
async fn a_conversation_that_is_not_answered_holds_up_no_other() {
    let server = Fake::new(vec![Next::Hang]);
    let submit = Device::new().start(server.clone());
    submit.send(message("stuck")).await.unwrap();
    while server.sent().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let mut other = message("other");
    other.conversation = Conversation {
        workspace_id: "ws-2".into(),
        ..conversation("s9")
    };
    let to = other.conversation.clone();
    submit.send(other).await.unwrap();
    let mut watch = submit.watch(&to);
    while !watch.next().await.unwrap().sending.is_empty() {}
    assert_eq!(server.accepted(), ["other"]);
    // The first is still on its way and arrives after its attempt's time.
    until(&submit, "s1", |rows| rows.is_empty()).await;
    assert_eq!(server.accepted(), ["other", "stuck"]);
}

/// Two composers of one chat (two windows, or one opened later) see the same
/// rows; the same message handed over twice is one message.
#[tokio::test]
async fn two_windows_on_one_chat_hold_one_message() {
    let server = Fake::new(vec![Next::Refuse(RefusalReason::ModelNotOffered)]);
    let submit = Device::new().start(server.clone());
    let (first, second) = (submit.clone(), submit.clone());
    let (a, b) = tokio::join!(first.send(message("m1")), second.send(message("m1")));
    assert_eq!(a.unwrap().created_at, b.unwrap().created_at);
    let refused = |rows: &[Row]| matches!(state(rows, "m1"), Some(RowState::Refused { .. }));
    let seen_by_one = until(&submit, "s1", refused).await;
    let seen_by_other = until(&submit, "s1", refused).await;
    assert_eq!(seen_by_one, seen_by_other);
    assert_eq!(server.sent(), ["m1"]);
    // It stays until one of them has saved the draft, and then is gone for both.
    let ack = Ack {
        conversation: conversation("s1"),
        message_id: "m1".into(),
    };
    assert!(submit.ack(&ack));
    assert!(!submit.ack(&ack));
    assert!(rows(&submit, "s1").await.is_empty());
    assert!(server.accepted().is_empty());
}

/// A refused message keeps its text and its files on this device, across a
/// restart, until a composer says it has them; later messages go on.
#[tokio::test]
async fn a_refused_message_keeps_its_files_until_the_draft_is_saved() {
    let server = Fake::new(vec![Next::Refuse(RefusalReason::PlanOrCreditsNeeded)]);
    let device = Device::new();
    let submit = device.start(server.clone());
    let mut send = message("m1");
    send.files = vec![device.file("notes.txt", b"the notes")];
    submit.send(send).await.unwrap();
    submit.send(message("m2")).await.unwrap();
    until(&submit, "s1", |rows| rows.len() == 1).await;
    assert_eq!(server.accepted(), ["m2"]);
    kill(submit).await;
    let submit = device.start(server.clone());
    let rows = rows(&submit, "s1").await;
    let RowState::Refused { refusal } = &rows[0].state else {
        panic!("{:?}", rows[0].state)
    };
    assert_eq!(refusal.reason, RefusalReason::PlanOrCreditsNeeded);
    assert_eq!(rows[0].submit.content.text, "Message m1");
    let kept = rows[0].files[0].path.clone();
    assert_eq!(std::fs::read(&kept).unwrap(), b"the notes");
    // A refused message is never sent again by itself.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(server.sent(), ["m1", "m2"]);
    submit.ack(&Ack {
        conversation: conversation("s1"),
        message_id: "m1".into(),
    });
    assert!(!Path::new(&kept).exists());
}

/// A file storage does not take is a refusal of the message; one it did not
/// answer for is uploaded again.
#[tokio::test]
async fn a_file_that_is_not_answered_for_is_uploaded_again_and_a_refused_one_ends_it() {
    let server = Fake::new(vec![]);
    server
        .upload_script
        .lock()
        .unwrap()
        .push_back(Some(UploadFailed::NoAnswer("503".into())));
    let device = Device::new();
    let submit = device.start(server.clone());
    let mut send = message("m1");
    send.files = vec![device.file("a.txt", b"a")];
    submit.send(send).await.unwrap();
    until(&submit, "s1", |rows| rows.is_empty()).await;
    assert_eq!(*server.uploads.lock().unwrap(), ["a.txt", "a.txt"]);

    let refused = Some(UploadFailed::Refused(
        zuse_protocol::methods::outbox::FILE_TOO_LARGE,
    ));
    server.upload_script.lock().unwrap().push_back(refused);
    let mut send = message("m2");
    send.files = vec![device.file("b.txt", b"b")];
    submit.send(send).await.unwrap();
    let rows = until(&submit, "s1", |rows| {
        state(rows, "m2") != Some(RowState::Sending)
    })
    .await;
    let RowState::Refused { refusal } = &rows[0].state else {
        panic!("{:?}", rows[0].state)
    };
    assert_eq!(refusal.code, "outbox_file_too_large");
    assert_eq!(server.sent(), ["m1"]);
}

/// A cancel before anything left this device is final at once. After, only
/// the server can say: `cancelled` makes it a draft, `started` leaves it a
/// record.
#[tokio::test]
async fn a_cancel_asks_the_server_once_the_message_may_have_left() {
    let to = conversation("s1");
    // Nothing left: its file never finished uploading.
    let server = Fake::new(vec![]);
    server.upload_script.lock().unwrap().push_back(None);
    let device = Device::new();
    let submit = device.start(server.clone());
    let mut send = message("m1");
    send.files = vec![device.file("a.txt", b"a")];
    submit.send(send).await.unwrap();
    assert!(submit.cancel(&to, "m1", false));
    let rows = until(&submit, "s1", |rows| {
        state(rows, "m1") == Some(RowState::Cancelled)
    })
    .await;
    assert!(Path::new(&rows[0].files[0].path).exists());
    assert!(server.acts.lock().unwrap().is_empty() && server.sent().is_empty());

    // On its way, not arrived: the server remembers the cancel.
    let server = Fake::new(vec![Next::Hang]);
    let submit = Device::new().start(server.clone());
    submit.send(message("m2")).await.unwrap();
    while server.sent().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(submit.cancel(&to, "m2", false));
    until(&submit, "s1", |rows| {
        state(rows, "m2") == Some(RowState::Cancelled)
    })
    .await;
    assert_eq!(*server.acts.lock().unwrap(), ["m2"]);
    assert!(server.accepted().is_empty());

    // Arrived and started before the cancel did: the record stands. Its turn
    // is stopped, asked until that is answered, unless it was removed.
    for discard in [true, false] {
        let server = Fake::new(vec![Next::TakenUnanswered, Next::Hang]);
        server.started.lock().unwrap().insert("m3".into());
        server.lost_stops.store(1, Ordering::SeqCst);
        let submit = Device::new().start(server.clone());
        submit.send(message("m3")).await.unwrap();
        while server.sent().len() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(submit.cancel(&to, "m3", discard));
        until(&submit, "s1", |rows| rows.is_empty()).await;
        assert_eq!(server.accepted(), ["m3"]);
        let stops = server.stops.lock().unwrap().len();
        assert_eq!(stops, if discard { 0 } else { 2 });
        // One this device no longer holds is not the outbox's.
        assert!(!submit.cancel(&to, "m3", discard));
    }
}

/// The person takes back a message nobody answered and sends another: the
/// new one goes at once, not after the old one's next attempt was due.
#[tokio::test]
async fn a_message_taken_back_between_attempts_holds_up_no_other() {
    let server = Fake::new(vec![Next::Lost]);
    let hour = Duration::from_secs(60 * 60);
    let timing = Timing {
        backoff: vec![hour],
        offline: hour,
        ..Timing::default()
    };
    let submit = Submit::new(server.clone(), Disk::default(), timing);
    submit.send(message("m1")).await.unwrap();
    while server.sent().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(submit.cancel(&conversation("s1"), "m1", false));
    submit.send(message("m2")).await.unwrap();
    let went = until(&submit, "s1", |rows| state(rows, "m2").is_none());
    let went = tokio::time::timeout(Duration::from_secs(10), went).await;
    assert!(went.is_ok(), "m2 waited for m1's next attempt");
    assert_eq!(server.accepted(), ["m2"]);
}

/// Whoever watches a conversation gets its records and settings, read again
/// when a message of it was taken.
#[tokio::test]
async fn a_watcher_sees_the_record_take_over_from_the_row() {
    let server = Fake::new(vec![Next::Lost]);
    let submit = Device::new().start(server.clone());
    let mut watch = submit.watch(&conversation("s1"));
    submit.send(message("m1")).await.unwrap();
    let mut saw_row = false;
    let watched = loop {
        let watched = watch.next().await.unwrap();
        saw_row |= state(&watched.sending, "m1") == Some(RowState::Sending);
        if watched.sending.is_empty() && !watched.records.is_empty() {
            break watched;
        }
    };
    assert!(saw_row);
    assert_eq!(watched.records[0].message_id, "m1");
    assert_eq!(watched.settings.unwrap().session_id, "s1");
}

#[test]
fn records_merge_by_id_and_keep_only_the_newest_finished() {
    let record = |id: usize, state: &str| {
        json!({"messageId":format!("m{id}"),"sessionId":"s1","state":state,"attempt":1,
            "revision":id,"acceptedAt":id,"input":{"text":""}})
    };
    let read = |records: Vec<serde_json::Value>, revision: i64| -> Records {
        let settings = json!({"sessionId":"s1","revision":revision});
        serde_json::from_value(
            json!({"records":records,"revision":revision,"more":false,"settings":settings}),
        )
        .unwrap()
    };
    let mut held = Held::default();
    let mut first: Vec<_> = (1..=100).map(|id| record(id, "finished")).collect();
    first.push(record(101, "held"));
    held.take(read(first, 101));
    assert_eq!(held.records.len(), RECENT_FINISHED + 1);
    assert_eq!(
        held.records[0].message_id,
        format!("m{}", 101 - RECENT_FINISHED)
    );
    held.take(read(vec![record(101, "started")], 102));
    assert_eq!(held.records.len(), RECENT_FINISHED + 1);
    assert_eq!(held.records.last().unwrap().state, MessageState::Started);
    assert_eq!(held.revision, Some(102));
    // An older view of the settings never replaces a newer one.
    held.take(read(vec![], 90));
    assert_eq!(held.settings.unwrap().revision, 102);
}

/// Whether the queue is paused is what the newest read says, and nothing a
/// record says: paused with nothing waiting, and not paused while a record
/// still reads held for a person's pause.
#[test]
fn a_watcher_hears_that_the_queue_is_paused_from_the_newest_read_alone() {
    let read = |records: serde_json::Value, paused: bool, revision: i64| -> Records {
        let settings = json!({"sessionId":"s1","revision":revision});
        let mut read =
            json!({"records":records,"revision":revision,"more":false,"settings":settings});
        if paused {
            read["paused"] = json!({});
        }
        serde_json::from_value(read).unwrap()
    };
    let mut held = Held::default();
    assert!(held.watched().paused.is_none());
    held.take(read(json!([]), true, 1));
    assert!(held.watched().paused.is_some());
    assert_eq!(
        serde_json::to_value(held.watched()).unwrap()["paused"],
        json!({})
    );
    let waits = json!([{"messageId":"m1","sessionId":"s1","state":"held","attempt":1,
        "heldReason":"paused-by-person","revision":2,"acceptedAt":2,"input":{"text":""}}]);
    held.take(read(waits, false, 2));
    assert!(held.watched().paused.is_none());
    assert!(
        serde_json::to_value(held.watched())
            .unwrap()
            .get("paused")
            .is_none()
    );
}

/// Remove is a cancel that keeps nothing: once the server confirms it the
/// row and its files are gone, and no draft gets the text. A cancel to edit
/// keeps the row for the draft (above).
#[tokio::test]
async fn a_removed_message_is_gone_once_the_server_confirms_the_cancel() {
    let to = conversation("s1");
    let server = Fake::new(vec![Next::Hang]);
    let device = Device::new();
    let submit = device.start(server.clone());
    let mut send = message("m1");
    send.files = vec![device.file("a.txt", b"a")];
    submit.send(send).await.unwrap();
    while server.sent().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(submit.cancel(&to, "m1", true));
    until(&submit, "s1", |rows| rows.is_empty()).await;
    assert_eq!(*server.acts.lock().unwrap(), ["m1"]);
    assert!(server.accepted().is_empty());
    assert!(!device.dir.path().join("outbox").join(digest("m1")).exists());
    // And after a restart there is still nothing to turn into a draft.
    kill(submit).await;
    assert!(rows(&device.start(server), "s1").await.is_empty());
}

/// I11: what an earlier run left is sent as soon as the engine runs, with
/// nobody watching the conversation and no view open.
#[tokio::test]
async fn saved_messages_are_sent_with_nobody_watching() {
    let server = Fake::new(vec![Next::Hang]);
    let device = Device::new();
    let submit = device.start(server.clone());
    submit.send(message("m1")).await.unwrap();
    while server.sent().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    kill(submit).await;
    let _running = device.start(server.clone());
    let arrived = tokio::time::timeout(Duration::from_secs(20), async {
        while server.accepted().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    arrived.await.expect("sent without a watcher");
    assert_eq!(server.accepted(), ["m1"]);
}

/// A file that started uploading when it was attached goes with its message
/// as it is: the send waits for that upload and does not upload it again.
#[tokio::test(start_paused = true)]
async fn a_file_uploaded_ahead_goes_with_its_message_and_is_not_uploaded_again() {
    let server = Fake::new(vec![]);
    let device = Device::new();
    let submit = device.start(server.clone());
    let mut file = device.file("shot.png", b"the picture");
    file.upload_id = Some("upload-1".into());
    let mut ahead = submit.prepare(Prepare {
        conversation: conversation("s1"),
        upload_id: "upload-1".into(),
        file: file.clone(),
    });
    let done = loop {
        let now = ahead.next().await.unwrap();
        if now.done {
            break now;
        }
    };
    assert_eq!((done.sent, done.total), (11, 11));
    let mut send = message("m1");
    send.files = vec![file];
    submit.send(send).await.unwrap();
    // The app lets go once the message is saved: the upload is the row's.
    drop(ahead);
    until(&submit, "s1", |rows| rows.is_empty()).await;
    assert_eq!(server.accepted(), ["m1"]);
    assert_eq!(*server.uploads.lock().unwrap(), ["shot.png"]);
    let sent = server.sent.lock().unwrap()[0].1.clone();
    assert!(sent.contains("asset-shot.png"), "{sent}");
    assert!(aheads(&submit.0.aheads).is_empty());
}

/// An upload ahead that failed, or that the app let go of before sending,
/// costs nothing: the message uploads the file itself.
#[tokio::test(start_paused = true)]
async fn a_file_whose_upload_ahead_failed_is_uploaded_with_its_message() {
    let server = Fake::new(vec![]);
    let refused = UploadFailed::Refused(zuse_protocol::methods::outbox::FILE_REFUSED);
    server
        .upload_script
        .lock()
        .unwrap()
        .push_back(Some(refused));
    let device = Device::new();
    let submit = device.start(server.clone());
    let mut file = device.file("shot.png", b"the picture");
    file.upload_id = Some("upload-1".into());
    let prepare = Prepare {
        conversation: conversation("s1"),
        upload_id: "upload-1".into(),
        file: file.clone(),
    };
    let mut ahead = submit.prepare(prepare.clone());
    while !ahead.next().await.unwrap().done {}
    let mut send = message("m1");
    send.files = vec![file.clone()];
    submit.send(send).await.unwrap();
    until(&submit, "s1", |rows| rows.is_empty()).await;
    assert_eq!(server.accepted(), ["m1"]);
    assert_eq!(server.uploads.lock().unwrap().len(), 2);
    drop(ahead);

    // Let go before any message named it: stopped and forgotten.
    server.upload_script.lock().unwrap().push_back(None);
    let mut ahead = submit.prepare(Prepare {
        upload_id: "upload-2".into(),
        ..prepare
    });
    assert!(!ahead.next().await.unwrap().done);
    drop(ahead);
    assert!(aheads(&submit.0.aheads).is_empty());
}

/// A row says how much of its files is up while they upload.
#[tokio::test(start_paused = true)]
async fn a_row_says_how_far_its_files_are() {
    let server = Fake::new(vec![]);
    // The first file never finishes.
    server.upload_script.lock().unwrap().push_back(None);
    let device = Device::new();
    let submit = device.start(server.clone());
    let mut send = message("m1");
    send.files = vec![
        device.file("a.bin", &[1; 100]),
        device.file("b.bin", &[2; 60]),
    ];
    submit.send(send).await.unwrap();
    let rows = until(&submit, "s1", |rows| {
        rows.iter().any(|row| row.uploaded > 0)
    })
    .await;
    assert_eq!((rows[0].uploaded, rows[0].upload_total), (50, 160));
}

/// A message for an account or organization that is not the one open now
/// waits, says why on its row, and goes as soon as its own is open again.
#[tokio::test(start_paused = true)]
async fn a_message_for_another_organization_says_it_waits_and_goes_when_it_is_open() {
    let server = Fake::new(vec![]);
    server.closed.store(true, Ordering::SeqCst);
    let submit = Device::new().start(server.clone());
    submit.send(message("m1")).await.unwrap();
    let waiting = |rows: &[Row]| rows.iter().any(|row| row.waiting_for.is_some());
    let rows = until(&submit, "s1", waiting).await;
    assert_eq!(
        rows[0].waiting_for.as_deref(),
        Some(zuse_protocol::methods::outbox::ANOTHER_ACCOUNT_OPEN)
    );
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert!(server.sent().is_empty(), "nothing is asked meanwhile");
    assert_eq!(state(&rows, "m1"), Some(RowState::Sending));
    server.closed.store(false, Ordering::SeqCst);
    until(&submit, "s1", |rows| rows.is_empty()).await;
    assert_eq!(server.accepted(), ["m1"]);
}

/// Taken back while another account is open: one that never left this device
/// returns at once, one that may have left waits quietly to be asked about.
#[tokio::test(start_paused = true)]
async fn a_message_taken_back_while_another_account_is_open_holds_nothing_up() {
    let (to, taken_back) = (conversation("s1"), Some(RowState::Cancelled));
    let server = Fake::new(vec![]);
    server.closed.store(true, Ordering::SeqCst);
    let submit = Device::new().start(server.clone());
    submit.send(message("m1")).await.unwrap();
    assert!(submit.cancel(&to, "m1", false));
    until(&submit, "s1", |rows| state(rows, "m1") == taken_back).await;

    let server = Fake::new(vec![Next::Hang]);
    let submit = Device::new().start(server.clone());
    submit.send(message("m2")).await.unwrap();
    while server.sent().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    server.closed.store(true, Ordering::SeqCst);
    assert!(submit.cancel(&to, "m2", false));
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert!(server.acts.lock().unwrap().is_empty());
    server.closed.store(false, Ordering::SeqCst);
    until(&submit, "s1", |rows| state(rows, "m2") == taken_back).await;
}
