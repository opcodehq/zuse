use super::*;
use base64::Engine as _;
use sha2::Digest as _;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

fn digest(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(bytes))
}

/// A stored chunk: its seq and bytes.
type Part = (u64, Vec<u8>);
/// One asset request: workspace, upload id, and the chunk's seq.
type Call = (String, String, Option<u64>);

/// The cloud service (object storage behind it) and the computer's
/// connection, recording what each received.
struct World {
    /// Chunks wait for a permit from the test while gated.
    gated: AtomicBool,
    permits: tokio::sync::Semaphore,
    /// Chunks sent ahead of Send are refused (a service without links, or a
    /// dropped connection).
    refuse_direct: AtomicBool,
    stored: Mutex<HashMap<String, Vec<Part>>>,
    chunks: Mutex<Vec<Call>>,
    commits: Mutex<Vec<Call>>,
    discards: Mutex<Vec<Call>>,
    admitted: Mutex<Vec<Value>>,
    /// Upload ids the computer received straight.
    computer: Mutex<Vec<String>>,
}
impl Default for World {
    fn default() -> Self {
        Self {
            gated: AtomicBool::new(false),
            permits: tokio::sync::Semaphore::new(0),
            refuse_direct: AtomicBool::new(false),
            stored: Mutex::default(),
            chunks: Mutex::default(),
            commits: Mutex::default(),
            discards: Mutex::default(),
            admitted: Mutex::default(),
            computer: Mutex::default(),
        }
    }
}
impl World {
    fn assembled(&self, upload: &str) -> Vec<u8> {
        let mut parts = self.stored.lock().unwrap()[upload].clone();
        parts.sort_by_key(|(seq, _)| *seq);
        parts.dedup_by_key(|(seq, _)| *seq);
        parts.into_iter().flat_map(|(_, bytes)| bytes).collect()
    }
}

struct Server(Arc<World>);
#[async_trait::async_trait]
impl zuse_rpc::RpcService for Server {
    async fn handle(
        &self,
        method: &str,
        params: Value,
    ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
        let world = &self.0;
        if method == "ClaimComputerPrimary" {
            return Ok(zuse_rpc::RpcReply::Value(json!({"deviceId":null})));
        }
        if method == methods::CLOUD_TASK_ASSET {
            let workspace = params["workspaceId"].as_str().unwrap().to_owned();
            let inner = &params["params"];
            let upload = inner["uploadId"].as_str().unwrap().to_owned();
            let action = params["method"].as_str().unwrap();
            if action == methods::UPLOAD_CHUNK {
                let seq = inner["seq"].as_u64().unwrap();
                if inner["directOnly"] == true && world.refuse_direct.load(Ordering::SeqCst) {
                    return Err(zuse_rpc::RpcError::Transport(
                        "This cloud service can't take files straight to storage yet.".into(),
                    ));
                }
                if world.gated.load(Ordering::SeqCst) {
                    world.permits.acquire().await.unwrap().forget();
                }
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(inner["data"].as_str().unwrap())
                    .unwrap();
                world
                    .chunks
                    .lock()
                    .unwrap()
                    .push((workspace, upload.clone(), Some(seq)));
                world
                    .stored
                    .lock()
                    .unwrap()
                    .entry(upload)
                    .or_default()
                    .push((seq, bytes));
                return Ok(zuse_rpc::RpcReply::Value(json!({"data":{}})));
            }
            if action == zuse_protocol::cloud_assets::DISCARD {
                world
                    .discards
                    .lock()
                    .unwrap()
                    .push((workspace, upload, None));
                return Ok(zuse_rpc::RpcReply::Value(
                    json!({"data":{"discarded":true}}),
                ));
            }
            assert_eq!(action, methods::UPLOAD_COMMIT);
            let bytes = world.assembled(&upload);
            world
                .commits
                .lock()
                .unwrap()
                .push((workspace, upload.clone(), None));
            return Ok(zuse_rpc::RpcReply::Value(json!({"data":{"asset":{
                "assetId":format!("asset_{upload}"),"originalName":inner["fileName"],
                "sizeBytes":bytes.len(),"sha256":digest(&bytes)}}})));
        }
        assert_eq!(method, methods::CLOUD_TASK_COMMAND);
        let request = params["request"].clone();
        let id = request["commandId"].clone();
        world.admitted.lock().unwrap().push(request);
        Ok(zuse_rpc::RpcReply::Value(
            json!({"accountId":"owner","organizationId":null,
                "data":{"commandId":id,"durablyAdmitted":true}}),
        ))
    }
}

struct Computer(Arc<World>);
#[async_trait::async_trait]
impl zuse_rpc::RpcService for Computer {
    async fn handle(
        &self,
        method: &str,
        params: Value,
    ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
        let id = params["uploadId"].as_str().unwrap().to_owned();
        if method == methods::UPLOAD_CHUNK {
            return Ok(zuse_rpc::RpcReply::Value(json!({})));
        }
        self.0.computer.lock().unwrap().push(id.clone());
        Ok(zuse_rpc::RpcReply::Value(
            json!({"path":format!("/home/zuse/uploads/{id}")}),
        ))
    }
}

struct Fixture {
    runtime: tokio::runtime::Runtime,
    world: Arc<World>,
    controller: crate::state::EngineHandle,
    composer: Entity<Composer>,
}
impl Fixture {
    /// An existing, awake cloud chat whose computer is connected.
    fn new(cx: &mut gpui::TestAppContext) -> Self {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let world = Arc::new(World::default());
        let (controller, engine) = {
            let _entered = runtime.enter();
            (
                crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(Arc::new(
                    Server(world.clone()),
                ))),
                crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(Arc::new(
                    Computer(world.clone()),
                ))),
            )
        };
        let state = cx.new(|_| {
            let mut state = crate::state::AppState::new();
            state.apply_cloud_account(json!({"user":{"id":"owner"},"orgId":null}));
            state.selected_chat = Some("session".into());
            state.connection = crate::state::ConnectionStatus::Ready;
            state.set_test_engine(engine);
            state
        });
        let composer = cx.new(|cx| Composer::new(state.clone(), cx));
        let f = Self {
            runtime,
            world,
            controller,
            composer,
        };
        f.bind("task", cx);
        f
    }
    /// Point the chat at `workspace`'s computer.
    fn bind(&self, workspace: &str, cx: &mut gpui::TestAppContext) {
        let _entered = self.runtime.enter();
        let target = crate::state::CloudTarget {
            controller: self.controller.clone(),
            subject: "owner".into(),
            organization: None,
            workspace: workspace.into(),
            initial_session: "session".into(),
        };
        self.composer.update(cx, |c, cx| {
            c.set_cloud_task(
                target,
                json!({"agent":"zuse","model":"test-model","runtimeMode":"full-access","queueRunSelectionVersion":1}),
                cx,
            );
        });
    }
    fn settle(&self, cx: &mut gpui::TestAppContext) {
        let _entered = self.runtime.enter();
        for _ in 0..12 {
            cx.run_until_parked();
            self.runtime.block_on(async {
                tokio::task::yield_now().await;
            });
        }
        cx.run_until_parked();
    }
    fn wait(&self, time: Duration, cx: &mut gpui::TestAppContext) {
        let steps = time.as_millis() / launch_upload::PAINT_INTERVAL.as_millis();
        for _ in 0..steps {
            cx.executor().advance_clock(launch_upload::PAINT_INTERVAL);
            self.settle(cx);
        }
    }
    /// Drop, paste or pick `files` into the draft.
    fn attach(&self, files: &[StagedAttachment], cx: &mut gpui::TestAppContext) {
        let _entered = self.runtime.enter();
        self.composer.update(cx, |c, cx| {
            let key = c.current_key.clone();
            c.adopt_staged_attachments(key, files.to_vec(), cx);
        });
    }
    /// Send the draft as it is.
    fn send(&self, text: &str, cx: &mut gpui::TestAppContext) {
        let _entered = self.runtime.enter();
        self.composer.update(cx, |c, cx| {
            c.input.update(cx, |input, cx| input.set_text(text, cx));
            assert!(c.send_cloud_task(text.into(), false, cx));
        });
    }
    fn rings(&self, cx: &mut gpui::TestAppContext) -> usize {
        self.composer
            .read_with(cx, |c, cx| c.input.read(cx).upload_rings.len())
    }
    fn chunks(&self) -> Vec<Call> {
        self.world.chunks.lock().unwrap().clone()
    }
    fn commits(&self) -> Vec<Call> {
        self.world.commits.lock().unwrap().clone()
    }
    fn discards(&self) -> Vec<Call> {
        self.world.discards.lock().unwrap().clone()
    }
    fn admitted(&self) -> Vec<Value> {
        self.world.admitted.lock().unwrap().clone()
    }
}

/// Distinct files of `chunks` upload chunks each.
fn files(count: u8, chunks: usize) -> Vec<StagedAttachment> {
    let len = zuse_protocol::cloud_assets::CHUNK_BYTES * chunks - 100;
    (0..count)
        .map(|n| {
            StagedAttachment::from_file(
                &format!("notes-{n}.txt"),
                (0..len as u32).map(|i| (i % 251) as u8 ^ n).collect(),
            )
        })
        .collect()
}

/// The message's stored files match `files`, in order.
fn assert_stored(world: &World, request: &Value, files: &[StagedAttachment]) {
    let stored = request["action"]["attachments"].as_array().unwrap();
    assert_eq!(stored.len(), files.len());
    for (asset, file) in stored.iter().zip(files) {
        assert_eq!(asset["sha256"], digest(file.bytes()), "in their order");
        let upload = asset["assetId"]
            .as_str()
            .unwrap()
            .trim_start_matches("asset_");
        assert_ne!(upload, file.id, "each upload has its own id");
        assert_eq!(digest(&world.assembled(upload)), digest(file.bytes()));
    }
    assert_eq!(
        request["action"]["payload"]["request"]["attachments"],
        json!([]),
        "nothing straight to the computer"
    );
}

#[gpui::test]
fn files_upload_on_attach_and_send_only_sends_the_message(cx: &mut gpui::TestAppContext) {
    let f = Fixture::new(cx);
    let files = files(3, 2);
    f.attach(&files, cx);
    f.settle(cx);
    // Up and committed before Send.
    assert_eq!(f.chunks().len(), 6);
    assert_eq!(f.commits().len(), 3);
    assert!(
        f.chunks()
            .iter()
            .all(|(workspace, _, _)| workspace == "task")
    );
    assert!(f.admitted().is_empty(), "nothing sent yet");
    assert_eq!(f.rings(cx), 0, "the rings go once the files are up");
    f.send("look at these", cx);
    f.settle(cx);
    // Send only had the message left.
    assert_eq!(f.chunks().len(), 6, "nothing uploaded again");
    assert_eq!(f.commits().len(), 3, "nothing committed again");
    let admitted = f.admitted();
    assert_eq!(admitted.len(), 1);
    assert_stored(&f.world, &admitted[0], &files);
    assert!(f.world.computer.lock().unwrap().is_empty());
    assert!(f.discards().is_empty());
    f.composer.read_with(cx, |c, _| {
        assert!(c.staged().is_empty());
        assert!(c.cloud.pre_upload.entries.is_empty());
        assert!(c.cloud.pending_native.is_none());
    });
}

#[gpui::test]
fn send_waits_for_files_still_going_up(cx: &mut gpui::TestAppContext) {
    let f = Fixture::new(cx);
    f.world.gated.store(true, Ordering::SeqCst);
    let files = files(2, 3);
    f.attach(&files, cx);
    f.settle(cx);
    assert_eq!(f.rings(cx), 2, "each chip shows its upload");
    f.send("right away", cx);
    f.wait(Duration::from_secs(1), cx);
    assert!(f.admitted().is_empty(), "the message waits for its files");
    let label = f
        .composer
        .read_with(cx, |c, _| c.cloud_send_upload().map(|p| p.label()));
    assert_eq!(label.as_deref(), Some("Uploading 2 files · 0%"));
    f.world.permits.add_permits(6);
    f.settle(cx);
    let admitted = f.admitted();
    assert_eq!(admitted.len(), 1, "sent as soon as they're up");
    assert_stored(&f.world, &admitted[0], &files);
    assert_eq!(f.chunks().len(), 6, "each chunk once");
    assert!(f.world.computer.lock().unwrap().is_empty());
}

#[gpui::test]
fn removing_a_chip_stops_its_upload_and_deletes_it(cx: &mut gpui::TestAppContext) {
    let f = Fixture::new(cx);
    let files = files(2, 3);
    // One already up, one still going up.
    f.attach(&files[..1], cx);
    f.settle(cx);
    assert_eq!(f.commits().len(), 1);
    let first_upload = f.commits()[0].1.clone();
    f.world.gated.store(true, Ordering::SeqCst);
    f.attach(&files[1..], cx);
    f.settle(cx);
    assert_eq!(f.chunks().len(), 3, "the second file's chunks wait");
    f.composer.update(cx, |c, cx| {
        c.remove_attachment(&files[0].id, cx);
        c.remove_attachment(&files[1].id, cx);
    });
    f.settle(cx);
    // The committed one is deleted at once.
    assert_eq!(f.discards(), vec![("task".into(), first_upload, None)]);
    // The other's requests in flight finish; nothing commits, and then it
    // is deleted too.
    f.world.permits.add_permits(3);
    f.wait(Duration::from_secs(1), cx);
    assert_eq!(f.commits().len(), 1, "the removed file never commits");
    let discards = f.discards();
    assert_eq!(discards.len(), 2);
    assert_ne!(discards[1].1, files[1].id);
    assert_eq!(f.rings(cx), 0);
    f.composer
        .read_with(cx, |c, _| assert!(c.cloud.pre_upload.entries.is_empty()));
}

#[gpui::test]
fn another_computer_gets_its_own_upload(cx: &mut gpui::TestAppContext) {
    let f = Fixture::new(cx);
    let files = files(1, 1);
    f.attach(&files, cx);
    f.settle(cx);
    let old = f.commits()[0].clone();
    assert_eq!(old.0, "task");
    // The chat now goes to another computer: the file goes up there, and
    // the first upload is deleted.
    f.bind("other", cx);
    f.settle(cx);
    assert_eq!(f.discards(), vec![old.clone()]);
    let commits = f.commits();
    assert_eq!(commits.len(), 2);
    assert_eq!(commits[1].0, "other");
    assert_ne!(commits[1].1, old.1, "a fresh upload");
    f.send("over there", cx);
    f.settle(cx);
    let admitted = f.admitted();
    assert_eq!(admitted.len(), 1);
    assert_eq!(
        admitted[0]["action"]["attachments"][0]["assetId"],
        format!("asset_{}", commits[1].1)
    );
}

#[gpui::test]
fn a_failed_upload_goes_the_usual_way_at_send(cx: &mut gpui::TestAppContext) {
    let f = Fixture::new(cx);
    // A service that hands out no links: nothing goes ahead of Send.
    f.world.refuse_direct.store(true, Ordering::SeqCst);
    let files = files(1, 1);
    f.attach(&files, cx);
    // Sent again with backoff, then given up.
    f.wait(Duration::from_secs(20), cx);
    assert!(f.chunks().is_empty(), "no bytes through the service");
    assert!(f.commits().is_empty());
    assert_eq!(f.rings(cx), 0);
    f.send("still works", cx);
    f.wait(Duration::from_secs(1), cx);
    // Sent as before: straight to the connected computer.
    let admitted = f.admitted();
    assert_eq!(admitted.len(), 1);
    assert_eq!(
        admitted[0]["action"]["payload"]["request"]["attachments"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(*f.world.computer.lock().unwrap(), vec![files[0].id.clone()]);
}

#[gpui::test]
fn a_dropped_request_is_sent_again_and_the_file_still_goes_ahead(cx: &mut gpui::TestAppContext) {
    let f = Fixture::new(cx);
    f.world.refuse_direct.store(true, Ordering::SeqCst);
    let files = files(1, 1);
    f.attach(&files, cx);
    f.settle(cx);
    // The connection comes back before the attempts run out.
    f.world.refuse_direct.store(false, Ordering::SeqCst);
    f.wait(Duration::from_secs(4), cx);
    assert_eq!(f.commits().len(), 1);
    f.send("after a blip", cx);
    f.settle(cx);
    assert_stored(&f.world, &f.admitted()[0], &files);
}
