//! ChatClient behavior against a hand-driven server end (channel pipes — no
//! WebSocket): handshake precision, backfill, push/ack retirement, and the
//! reconnect re-push path. Virtual clock (`start_paused`) so backoff and
//! deadlines cost nothing.

use std::collections::VecDeque;
use std::sync::Mutex;

use super::*;
use crate::chat_frames::{decode, encode, frame_type};

// ── plumbing: linked pipes + scripted connector ─────────────────────────────

struct ServerEnd {
    tx: mpsc::Sender<Vec<u8>>,
    rx: mpsc::Receiver<Vec<u8>>,
}

fn pipe_pair() -> (BinPipe, ServerEnd) {
    let (c2s_tx, c2s_rx) = mpsc::channel(64);
    let (s2c_tx, s2c_rx) = mpsc::channel(64);
    (
        BinPipe {
            tx: c2s_tx,
            rx: s2c_rx,
        },
        ServerEnd {
            tx: s2c_tx,
            rx: c2s_rx,
        },
    )
}

struct ChanConnector {
    pipes: Mutex<VecDeque<BinPipe>>,
}

impl BinConnector for ChanConnector {
    fn connect(&self) -> BoxFuture<'static, Result<BinPipe, SyncError>> {
        let pipe = lock(&self.pipes).pop_front();
        Box::pin(async move { pipe.ok_or(SyncError::Closed) })
    }
}

// ── sink + fetcher doubles ──────────────────────────────────────────────────

#[derive(Default)]
struct RecordingSink {
    rows: Mutex<Vec<(Vec<u8>, u64)>>,
    replay_rows: Mutex<Vec<u64>>,
    checkpoints: Mutex<Vec<(Vec<u8>, u64)>>,
    cursor_advances: Mutex<Vec<u64>>,
    frontier_contained: std::sync::atomic::AtomicBool,
    verified_cursor: std::sync::atomic::AtomicBool,
    pending_until_checkpoint: std::sync::atomic::AtomicBool,
    /// Global apply order across rows and checkpoints — the overlap test
    /// pins "checkpoint imports before any row that buffered during it".
    ops: Mutex<Vec<String>>,
}

impl ChatDocSink for RecordingSink {
    fn cursor_is_verified(&self) -> bool {
        self.verified_cursor
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    fn apply_replay_row(&self, bytes: &[u8], cursor: u64) -> RowImportOutcome {
        lock(&self.replay_rows).push(cursor);
        self.apply_row(bytes, cursor)
    }
    fn apply_row(&self, bytes: &[u8], cursor: u64) -> RowImportOutcome {
        if self
            .pending_until_checkpoint
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return RowImportOutcome::PendingDependencies;
        }
        lock(&self.rows).push((bytes.to_vec(), cursor));
        lock(&self.ops).push(format!("row@{cursor}"));
        RowImportOutcome::Applied
    }
    fn apply_checkpoint(&self, bytes: &[u8], cursor: u64) -> Result<(), String> {
        self.pending_until_checkpoint
            .store(false, std::sync::atomic::Ordering::Relaxed);
        lock(&self.checkpoints).push((bytes.to_vec(), cursor));
        lock(&self.ops).push(format!("ckpt@{cursor}"));
        Ok(())
    }
    fn contains_frontier(&self, _frontier: &[u8]) -> bool {
        self.frontier_contained
            .load(std::sync::atomic::Ordering::Relaxed)
    }
    fn advance_cursor(&self, cursor: u64) {
        lock(&self.cursor_advances).push(cursor);
    }
}

struct FixedFetcher {
    bytes: Vec<u8>,
    calls: Arc<std::sync::atomic::AtomicU64>,
}

impl CheckpointFetcher for FixedFetcher {
    fn fetch(&self) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        self.calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let bytes = self.bytes.clone();
        Box::pin(async move { Ok(bytes) })
    }
}

// ── server-side script helpers ──────────────────────────────────────────────

async fn expect_kind(end: &mut ServerEnd, kind: u8) -> wire::WireFrame {
    let bytes = end.rx.recv().await.expect("client hung up");
    let frame = decode(&bytes).expect("client sent undecodable frame");
    assert_eq!(frame.kind, kind, "unexpected protocol frame");
    frame
}

async fn send(end: &ServerEnd, kind: u8, header: serde_json::Value, payload: &[u8]) {
    end.tx.send(encode(kind, &header, payload)).await.unwrap();
}

/// Answer hello with `state`, then serve the rows request with `rows`.
/// Returns the observed `after` from the rows request. `expect_exclude`
/// pins the F1 rule: the process's FIRST backfill must redownload own rows
/// (false), same-process reconnects skip them (true).
async fn serve_join(
    end: &mut ServerEnd,
    state: serde_json::Value,
    frontier: &[u8],
    rows: Vec<(u64, &str, Vec<u8>)>,
    expect_exclude: bool,
) -> u64 {
    let hello = expect_kind(end, frame_type::HELLO).await;
    assert!(hello.header["device"].is_string());
    let head_seq = state["headSeq"].as_u64().unwrap();
    send(end, frame_type::STATE, state, frontier).await;
    let req = expect_kind(end, frame_type::ROWS_REQ).await;
    assert_eq!(req.header["excludeOwn"], expect_exclude);
    let after = req.header["after"].as_u64().unwrap();
    for (seq, device, bytes) in rows {
        send(
            end,
            frame_type::ROW,
            serde_json::json!({"seq": seq, "device": device, "batchId": format!("b{seq}")}),
            &bytes,
        )
        .await;
    }
    send(
        end,
        frame_type::ROWS_DONE,
        serde_json::json!({"headSeq": head_seq}),
        &[],
    )
    .await;
    after
}

fn connector(pipes: Vec<BinPipe>) -> Arc<ChanConnector> {
    Arc::new(ChanConnector {
        pipes: Mutex::new(pipes.into_iter().collect()),
    })
}

fn fetcher(bytes: &[u8]) -> (Arc<FixedFetcher>, Arc<std::sync::atomic::AtomicU64>) {
    let calls = Arc::new(std::sync::atomic::AtomicU64::new(0));
    (
        Arc::new(FixedFetcher {
            bytes: bytes.to_vec(),
            calls: calls.clone(),
        }),
        calls,
    )
}

// ── plan_catch_up (pure) ────────────────────────────────────────────────────

#[test]
fn catch_up_plan_covers_the_decision_table() {
    let state = |head: u64, ckpt: u64| wire::StateHeader {
        head_seq: head,
        seq_floor: ckpt,
        checkpoint_seq: ckpt,
        checkpoint_size: if ckpt > 0 { 1000 } else { 0 },
        row_count: 0,
        row_bytes: 0,
    };
    // Seeded-at-zero room (M1): checkpointSeq 0 but a real blob — the
    // presence test is SIZE; a fresh reader must fetch the seed.
    let seeded = wire::StateHeader {
        head_seq: 0,
        seq_floor: 0,
        checkpoint_seq: 0,
        checkpoint_size: 276_000,
        row_count: 0,
        row_bytes: 0,
    };
    assert_eq!(
        plan_catch_up(0, &seeded, false),
        CatchUpPlan::CheckpointThenRows { after: 0 }
    );
    assert_eq!(
        plan_catch_up(0, &seeded, true),
        CatchUpPlan::RowsOnly { after: 0 }
    );
    // Empty room / no checkpoint: rows from the cursor.
    assert_eq!(
        plan_catch_up(0, &state(0, 0), true),
        CatchUpPlan::RowsOnly { after: 0 }
    );
    assert_eq!(
        plan_catch_up(4, &state(9, 0), true),
        CatchUpPlan::RowsOnly { after: 4 }
    );
    // Frontier contained: skip the checkpoint even from an older cursor.
    assert_eq!(
        plan_catch_up(2, &state(9, 5), true),
        CatchUpPlan::RowsOnly { after: 5 }
    );
    assert_eq!(
        plan_catch_up(7, &state(9, 5), true),
        CatchUpPlan::RowsOnly { after: 7 }
    );
    // Frontier missing: checkpoint first, rows after it.
    assert_eq!(
        plan_catch_up(2, &state(9, 5), false),
        CatchUpPlan::CheckpointThenRows { after: 5 }
    );
    // Server lost state (cursor ahead of head): cursor is meaningless.
    assert_eq!(
        plan_catch_up(50, &state(3, 0), true),
        CatchUpPlan::RowsOnly { after: 0 }
    );
}

// ── end-to-end actor behavior ───────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn missing_frontier_fetches_and_imports_the_checkpoint_first() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, fetch_calls) = fetcher(b"checkpoint-bytes");

    let server = tokio::spawn(async move {
        let after = serve_join(
            &mut end,
            serde_json::json!({"headSeq": 6, "seqFloor": 5, "checkpointSeq": 5,
                "checkpointSize": 16, "rowCount": 1, "rowBytes": 10}),
            &[9, 9, 9],
            vec![(6, "dev-b", vec![6])],
            false,
        )
        .await;
        assert_eq!(after, 5, "rows resume after the checkpoint");
        end
    });

    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe]),
        sink.clone(),
        fetch,
        "dev-a",
        2,
        ChatTuning::default(),
    )
    .await
    .expect("join succeeds");
    server.await.unwrap();

    assert_eq!(fetch_calls.load(std::sync::atomic::Ordering::Relaxed), 1);
    assert_eq!(
        *lock(&sink.checkpoints),
        vec![(b"checkpoint-bytes".to_vec(), 5)]
    );
    assert_eq!(*lock(&sink.rows), vec![(vec![6u8], 6)]);
    client.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn unacked_pushes_survive_reconnect_and_acks_retire_them() {
    let (pipe1, mut end1) = pipe_pair();
    let (pipe2, mut end2) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");

    let empty_state = serde_json::json!({"headSeq": 0, "seqFloor": 0,
        "checkpointSeq": 0, "checkpointSize": 0, "rowCount": 0, "rowBytes": 0});

    let s1 = tokio::spawn({
        let state = empty_state.clone();
        async move {
            serve_join(&mut end1, state, &[], vec![], false).await;
            // Receive the push but die before acking — the client must
            // re-push the SAME batch id on the next session.
            let push = expect_kind(&mut end1, frame_type::PUSH).await;
            let batch_id = push.header["batchId"].as_str().unwrap().to_string();
            assert_eq!(push.payload, vec![0xd1u8]);
            drop(end1); // socket dies
            batch_id
        }
    });

    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe1, pipe2]),
        sink.clone(),
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
    )
    .await
    .expect("join succeeds");

    client.enqueue_update(vec![0xd1]);
    let first_batch = s1.await.unwrap();
    assert_eq!(
        client.stats().pending_pushes,
        1,
        "unacked batch stays queued"
    );

    // Second session: same handshake, then the replayed push gets acked.
    let s2 = tokio::spawn({
        let state = empty_state.clone();
        async move {
            serve_join(&mut end2, state, &[], vec![], true).await;
            let push = expect_kind(&mut end2, frame_type::PUSH).await;
            let batch_id = push.header["batchId"].as_str().unwrap().to_string();
            send(
                &end2,
                frame_type::ACK,
                serde_json::json!({"batchId": batch_id, "seq": 1, "dup": false}),
                &[],
            )
            .await;
            (batch_id, end2)
        }
    });
    let (replayed_batch, _keep_alive) = s2.await.unwrap();
    assert_eq!(
        replayed_batch, first_batch,
        "reconnect replays the same batch id"
    );

    // Ack lands asynchronously — wait for the pending queue to drain.
    let mut events = client.events();
    while client.stats().pending_pushes > 0 {
        let _ = events.recv().await;
    }
    assert_eq!(client.stats().cursor, 1, "ack advanced the cursor");
    assert_eq!(*lock(&sink.cursor_advances), vec![1]);
    client.shutdown().await;
}

// ── 2026-08-10 review fixes (F1–F4) ─────────────────────────────────────────

/// F2: a permanent server verdict (`too_large`) retires the batch from the
/// replay queue; a transient one (`quota`) keeps it and re-pushes on the
/// retry clock without waiting for a new enqueue.
#[tokio::test(start_paused = true)]
async fn permanent_rejection_retires_transient_keeps_and_retries() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");
    let empty_state = serde_json::json!({"headSeq": 0, "seqFloor": 0,
        "checkpointSeq": 0, "checkpointSize": 0, "rowCount": 0, "rowBytes": 0});

    let server = tokio::spawn(async move {
        serve_join(&mut end, empty_state, &[], vec![], false).await;
        // First batch: permanently rejected.
        let doomed = expect_kind(&mut end, frame_type::PUSH).await;
        let doomed_id = doomed.header["batchId"].as_str().unwrap().to_string();
        send(
            &end,
            frame_type::ERROR,
            serde_json::json!({"code": "too_large", "message": "push rejected", "batchId": doomed_id}),
            &[],
        )
        .await;
        // Second batch: quota-limited once, then replayed by the retry clock
        // (no further enqueue nudges) and acked.
        let quotad = expect_kind(&mut end, frame_type::PUSH).await;
        let quotad_id = quotad.header["batchId"].as_str().unwrap().to_string();
        send(
            &end,
            frame_type::ERROR,
            serde_json::json!({"code": "quota", "message": "later", "batchId": quotad_id}),
            &[],
        )
        .await;
        let replay = expect_kind(&mut end, frame_type::PUSH).await;
        assert_eq!(
            replay.header["batchId"].as_str().unwrap(),
            quotad_id,
            "retry clock replays the SAME quota-limited batch"
        );
        send(
            &end,
            frame_type::ACK,
            serde_json::json!({"batchId": quotad_id, "seq": 1, "dup": false}),
            &[],
        )
        .await;
        end
    });

    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe]),
        sink.clone(),
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
    )
    .await
    .expect("join succeeds");

    let mut events = client.events();
    client.enqueue_update(vec![0xd0]); // doomed
    // Retirement lands asynchronously; PushRejected marks it.
    loop {
        if let Ok(ChatEvent::PushRejected) = events.recv().await {
            break;
        }
    }
    assert_eq!(client.stats().pending_pushes, 0, "doomed batch retired");

    client.enqueue_update(vec![0xb0]);
    let _keep = server.await.unwrap();
    while client.stats().pending_pushes > 0 {
        let _ = events.recv().await;
    }
    assert_eq!(client.stats().cursor, 1, "quota batch eventually landed");
    assert!(client.stats().rejected >= 2);
    client.shutdown().await;
}

// ── 450kbps cold-open: overlap + early push ─────────────────────────────────

/// A checkpoint that EXISTS (size > 0) but whose frontier payload is empty
/// must be fetched, not skipped: the empty-frontier-means-contained shortcut
/// made every fresh reader of such a room skip the chat's founding ops and
/// park all dependent rows invisibly ("Add Tweets" incident, 2026-08-18).
/// Fetching is always safe (full-state merge); skipping history never is.
#[test]
fn empty_frontier_with_real_checkpoint_is_not_contained() {
    let state = wire::StateHeader {
        head_seq: 75,
        seq_floor: 5,
        checkpoint_seq: 5,
        checkpoint_size: 2728,
        row_count: 70,
        row_bytes: 17150,
    };
    // The sink cannot vouch for a frontier it cannot read — an empty payload
    // must plan a checkpoint fetch for a cursor-0 reader.
    assert_eq!(
        plan_catch_up(0, &state, false),
        CatchUpPlan::CheckpointThenRows { after: 5 },
        "fresh reader must fetch a present checkpoint when the frontier is unreadable"
    );
}

// ── flaky-network suite (durable-by-design §Phase 3) ────────────────────────
//
// The deterministic drop harness: a scripted connector where each dial slot
// is either a live pipe or a refusal, with connect times recorded on the
// virtual clock. The contract under test: every send delivers exactly once
// or surfaces a visible degraded state — silence is a failure.

/// Tests that flip the process-global OS-path flag or assert precise dial
/// timing serialize through this: a park triggered by one test inflates
/// another's measured backoff gaps.
static PATH_AND_TIMING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct FlakyConnector {
    /// One entry per dial: `Some(pipe)` connects, `None` refuses.
    script: Mutex<VecDeque<Option<BinPipe>>>,
    /// Virtual-clock instant of every dial attempt (gap assertions).
    times: Mutex<Vec<tokio::time::Instant>>,
}

impl FlakyConnector {
    fn new(script: Vec<Option<BinPipe>>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into_iter().collect()),
            times: Mutex::new(Vec::new()),
        })
    }
    fn dial_times(&self) -> Vec<tokio::time::Instant> {
        lock(&self.times).clone()
    }
}

impl BinConnector for FlakyConnector {
    fn connect(&self) -> BoxFuture<'static, Result<BinPipe, SyncError>> {
        lock(&self.times).push(tokio::time::Instant::now());
        let slot = lock(&self.script).pop_front().flatten();
        Box::pin(async move { slot.ok_or(SyncError::Closed) })
    }
}

fn empty_state_json() -> serde_json::Value {
    serde_json::json!({"headSeq": 0, "seqFloor": 0,
        "checkpointSeq": 0, "checkpointSize": 0, "rowCount": 0, "rowBytes": 0})
}

/// A network that drops the socket mid-push and then refuses two dials must
/// still deliver the batch EXACTLY once (same batch id, one ack, cursor 1)
/// and must narrate the outage (Disconnected event + disconnect counters) —
/// the UI-truth signal the pill and Queued badges ride on.
#[tokio::test(start_paused = true)]
async fn drops_and_refused_dials_deliver_the_push_exactly_once() {
    let _serial = PATH_AND_TIMING.lock().await;
    let (pipe1, mut end1) = pipe_pair();
    let (pipe2, mut end2) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");
    // Dial script: connect, then two refusals (the flap), then recover.
    let flaky = FlakyConnector::new(vec![Some(pipe1), None, None, Some(pipe2)]);

    let s1 = tokio::spawn({
        let state = empty_state_json();
        async move {
            serve_join(&mut end1, state, &[], vec![], false).await;
            let push = expect_kind(&mut end1, frame_type::PUSH).await;
            let batch_id = push.header["batchId"].as_str().unwrap().to_string();
            drop(end1); // mid-push socket death: no ack
            batch_id
        }
    });

    let client = ChatClient::connect_with_tuned(
        flaky.clone(),
        sink.clone(),
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
    )
    .await
    .expect("first join succeeds");
    let mut events = client.events();

    client.enqueue_update(vec![0xEE]);
    let first_batch = s1.await.unwrap();

    // The outage narrates: a Disconnected event reaches subscribers.
    let mut saw_disconnect = false;
    // Serve the recovery session concurrently so the actor can get there.
    let s2 = tokio::spawn({
        let state = empty_state_json();
        async move {
            serve_join(&mut end2, state, &[], vec![], true).await;
            let push = expect_kind(&mut end2, frame_type::PUSH).await;
            let batch_id = push.header["batchId"].as_str().unwrap().to_string();
            send(
                &end2,
                frame_type::ACK,
                serde_json::json!({"batchId": batch_id, "seq": 1, "dup": false}),
                &[],
            )
            .await;
            (batch_id, end2)
        }
    });
    let (replayed, _keep_alive) = s2.await.unwrap();
    assert_eq!(
        replayed, first_batch,
        "the SAME batch replays — no dupes, no loss"
    );

    while client.stats().pending_pushes > 0 {
        if matches!(events.recv().await, Ok(ChatEvent::Disconnected)) {
            saw_disconnect = true;
        }
    }
    while let Ok(event) = events.try_recv() {
        if matches!(event, ChatEvent::Disconnected) {
            saw_disconnect = true;
        }
    }
    assert!(
        saw_disconnect,
        "the outage must surface as a Disconnected event"
    );
    let stats = client.stats();
    assert_eq!(stats.cursor, 1, "exactly one ack advanced the cursor");
    assert_eq!(*lock(&sink.cursor_advances), vec![1]);
    assert!(
        stats.disconnects >= 1,
        "disconnect counter recorded the drop"
    );
    assert_eq!(
        flaky.dial_times().len(),
        4,
        "exactly the scripted dials: join, two refusals, recovery"
    );
    client.shutdown().await;
}

// ── row-gap contiguity + repair (2026-08-19 empty-doc/advanced-cursor wedge) ─

/// A persisted cursor over a CHECKPOINT-LESS room gets amnesty to zero on
/// the first join: if any past import parked (the wedge left on disk by the
/// pre-fix race), the full refetch materializes it — bounded by the
/// checkpoint threshold policy, and re-imports are no-ops.
#[tokio::test(start_paused = true)]
async fn checkpointless_amnesty_refetches_from_zero() {
    let (pipe, mut end) = pipe_pair();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");

    let server = tokio::spawn(async move {
        let after = serve_join(
            &mut end,
            serde_json::json!({"headSeq": 3, "seqFloor": 0, "checkpointSeq": 0,
                "checkpointSize": 0, "rowCount": 3, "rowBytes": 96}),
            &[],
            vec![
                (1, "dev-b", vec![0x01]),
                (2, "dev-b", vec![0x02]),
                (3, "dev-b", vec![0x03]),
            ],
            false,
        )
        .await;
        assert_eq!(after, 0, "amnesty must refetch the whole log");
        end
    });

    // Persisted cursor 3 — the on-disk wedge shape (doc may have parked).
    let client = ChatClient::connect_with_tuned(
        connector(vec![pipe]),
        sink.clone(),
        fetch,
        "dev-a",
        3,
        ChatTuning::default(),
    )
    .await
    .expect("join succeeds");
    let end = server.await.unwrap();

    assert_eq!(
        *lock(&sink.rows),
        vec![(vec![0x01], 1), (vec![0x02], 2), (vec![0x03], 3)],
        "all rows re-imported from zero"
    );
    assert_eq!(client.stats().cursor, 3);
    drop(end);
    client.shutdown().await;
}

struct JournalSink(crate::DocsStore, RecordingSink);
impl ChatDocSink for JournalSink {
    fn pending_updates(&self) -> Result<Vec<(String, Vec<u8>)>, String> {
        self.0
            .pending_chat_updates("impaired")
            .map_err(|e| e.to_string())
    }
    fn persist_update(&self, id: &str, bytes: &[u8]) -> Result<(), String> {
        self.0
            .enqueue_chat_update("impaired", id, bytes)
            .map_err(|e| e.to_string())
    }
    fn acknowledge_update(&self, id: &str) -> Result<(), String> {
        self.0
            .acknowledge_chat_update("impaired", id)
            .map_err(|e| e.to_string())
    }
    fn apply_row(&self, bytes: &[u8], cursor: u64) -> RowImportOutcome {
        self.1.apply_row(bytes, cursor)
    }
    fn apply_checkpoint(&self, bytes: &[u8], cursor: u64) -> Result<(), String> {
        self.1.apply_checkpoint(bytes, cursor)
    }
    fn contains_frontier(&self, bytes: &[u8]) -> bool {
        self.1.contains_frontier(bytes)
    }
    fn advance_cursor(&self, cursor: u64) {
        self.1.advance_cursor(cursor);
    }
}

/// HTTP seam fault injector. Requests cost 1.2 s; the first push commits but
/// its acknowledgment is lost. WebSocket dials are refused independently.
type AttemptedBatches = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

#[derive(Default)]
struct LostAckHttp {
    attempts: AttemptedBatches,
    committed: Arc<Mutex<std::collections::BTreeMap<String, Vec<u8>>>>,
}
impl ChatTransport for LostAckHttp {
    fn push(&self, id: String, bytes: Vec<u8>) -> BoxFuture<'static, Result<String, SyncError>> {
        let attempts = self.attempts.clone();
        let committed = self.committed.clone();
        Box::pin(async move {
            tokio::time::sleep(Duration::from_millis(1200)).await;
            lock(&attempts).push((id.clone(), bytes.clone()));
            let dup = lock(&committed).insert(id.clone(), bytes).is_some();
            if !dup {
                return Err(SyncError::Closed);
            }
            Ok(serde_json::json!({"batchId": id, "seq": 2, "dup": true}).to_string())
        })
    }
    fn fetch_rows(&self, after: u64) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
        let committed = self.committed.clone();
        Box::pin(async move {
            tokio::time::sleep(Duration::from_millis(1200)).await;
            let committed = lock(&committed);
            let head = if committed.is_empty() { 1 } else { 2 };
            let mut frames = vec![encode(
                frame_type::STATE,
                &serde_json::json!({
                    "headSeq": head, "seqFloor": 0, "checkpointSeq": 0,
                    "checkpointSize": 0, "rowCount": head, "rowBytes": 20
                }),
                &[],
            )];
            if after < 1 {
                frames.push(encode(
                    frame_type::ROW,
                    &serde_json::json!({
                        "seq": 1, "device": "remote", "batchId": "remote-batch"
                    }),
                    b"remote-row",
                ));
            }
            if after < 2 {
                for (id, bytes) in committed.iter() {
                    frames.push(encode(
                        frame_type::ROW,
                        &serde_json::json!({
                            "seq": 2, "device": "local", "batchId": id
                        }),
                        bytes,
                    ));
                }
            }
            frames.push(encode(
                frame_type::ROWS_DONE,
                &serde_json::json!({"headSeq": head}),
                &[],
            ));
            let mut body = Vec::new();
            for frame in frames {
                body.extend_from_slice(&(frame.len() as u32).to_le_bytes());
                body.extend(frame);
            }
            Ok(body)
        })
    }
}

#[tokio::test(start_paused = true)]
async fn blocked_websockets_deliver_reopened_outbox_over_http_despite_lost_ack() {
    let _serial = PATH_AND_TIMING.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let bytes = b"durable-local-row";
    {
        let store = crate::DocsStore::open(dir.path()).unwrap();
        store
            .enqueue_chat_update("impaired", "stable-batch", bytes)
            .unwrap();
    } // Reopen the database, as after a process restart while offline.
    let sink = Arc::new(JournalSink(
        crate::DocsStore::open(dir.path()).unwrap(),
        RecordingSink::default(),
    ));
    let transport = Arc::new(LostAckHttp::default());
    let blocked = FlakyConnector::new(vec![]);
    let (fetch, _) = fetcher(b"");
    let started = tokio::time::Instant::now();
    let client = ChatClient::connect_with_transport(
        blocked.clone(),
        sink.clone(),
        fetch,
        "local",
        0,
        ChatTuning::default(),
        Some(transport.clone()),
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        while client.stats().pending_pushes != 0 || client.stats().cursor != 2 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("HTTP fallback did not drain the durable outbox");
    assert!(!client.stats().connected, "no WebSocket ever connected");
    assert!(!blocked.dial_times().is_empty());
    assert_eq!(
        *lock(&transport.attempts),
        vec![("stable-batch".into(), bytes.to_vec()); 2]
    );
    assert_eq!(lock(&transport.committed).len(), 1);
    assert!(sink.pending_updates().unwrap().is_empty());
    assert_eq!(lock(&sink.1.rows)[0], (b"remote-row".to_vec(), 1));
    println!(
        "HTTP seam: all WS refused, reopened SQLite outbox, 1.2s/request, first ACK lost; attempts=2, unique batches=1, cursor=2, pending=0, convergence={:?}",
        started.elapsed()
    );
    client.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn http_repairs_socket_gap_without_clearing_a_newer_gap() {
    struct GatedHttp(mpsc::UnboundedSender<oneshot::Sender<Vec<u8>>>);
    impl ChatTransport for GatedHttp {
        fn fetch_rows(&self, _: u64) -> BoxFuture<'static, Result<Vec<u8>, SyncError>> {
            let (tx, rx) = oneshot::channel();
            self.0.send(tx).unwrap();
            Box::pin(async move { rx.await.map_err(|_| SyncError::Closed) })
        }
        fn push(&self, _: String, _: Vec<u8>) -> BoxFuture<'static, Result<String, SyncError>> {
            Box::pin(async { panic!("no outgoing updates") })
        }
    }
    fn response(head: u64) -> Vec<u8> {
        let mut frames = vec![encode(
            frame_type::STATE,
            &serde_json::json!({
                "headSeq":head,"seqFloor":0,"checkpointSeq":0,"checkpointSize":0,
                "rowCount":head,"rowBytes":0
            }),
            &[],
        )];
        for seq in 1..=head {
            frames.push(encode(
                frame_type::ROW,
                &serde_json::json!({
                    "seq":seq,"device":"peer","batchId":format!("b{seq}")
                }),
                b"edit",
            ));
        }
        frames.push(encode(
            frame_type::ROWS_DONE,
            &serde_json::json!({"headSeq":head}),
            &[],
        ));
        let mut body = Vec::new();
        for f in frames {
            body.extend_from_slice(&(f.len() as u32).to_le_bytes());
            body.extend(f);
        }
        body
    }
    let (requests, mut pulls) = mpsc::unbounded_channel();
    let sink = Arc::new(RecordingSink::default());
    let (fetch, _) = fetcher(b"");
    let client = ChatClient::connect_with_transport(
        connector(vec![]),
        sink.clone(),
        fetch,
        "dev-a",
        0,
        ChatTuning::default(),
        Some(Arc::new(GatedHttp(requests))),
    )
    .await
    .unwrap();
    let initial = pulls.recv().await.unwrap();
    apply_remote_row(&client.shared, sink.as_ref(), b"edit", 2, false);
    let ticket = client.request_catch_up();
    initial.send(response(0)).unwrap();
    let fresh = pulls.recv().await.unwrap();
    assert!(!client.catch_up_completed(ticket));
    // A socket row proves another hole while this HTTP response is in flight.
    apply_remote_row(&client.shared, sink.as_ref(), b"edit", 4, false);
    fresh.send(response(2)).unwrap();
    let repair = pulls.recv().await.unwrap();
    assert!(
        !client.catch_up_completed(ticket),
        "HTTP cleared a newer row gap"
    );
    assert!(!client.delivery_live());
    repair.send(response(4)).unwrap();
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    assert!(client.catch_up_completed(ticket));
    assert!(client.delivery_live(), "HTTP alone must restore delivery");
    assert_eq!(client.stats().cursor, 4);
    client.shutdown().await;
}
