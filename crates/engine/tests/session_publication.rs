//! Real Codex adapter + engine persistence + ChatClient over a loopback relay.
//! Faults are injected only in temporary profiles and the test relay.
use futures::{SinkExt, StreamExt};
use loro::{ExportMode, LoroDoc};
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use zuse_doc::SessionDoc;
use zuse_engine::EdgeConfig;
use zuse_protocol::HarnessId;
use zuse_sync::DocsStore;
use zuse_sync::chat_frames::{decode, encode, frame_type};
const CHAT: &str = "publication-regression";

#[derive(Default)]
struct Room {
    rows: Vec<(String, Vec<u8>)>,
    ids: HashMap<String, u64>,
    clients: Vec<mpsc::UnboundedSender<Vec<u8>>>,
    checkpoint_attempts: usize,
    checkpoints: Vec<(Vec<u8>, String)>,
}
async fn relay(
    checkpoint: Vec<u8>,
) -> (
    String,
    Arc<Mutex<Room>>,
    Arc<AtomicBool>,
    tokio::task::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let state = Arc::new(Mutex::new(Room::default()));
    let ack = Arc::new(AtomicBool::new(false));
    let shared = state.clone();
    let send_ack = ack.clone();
    let frontier = LoroDoc::decode_import_blob_meta(&checkpoint, true)
        .unwrap()
        .partial_end_vv
        .encode();
    let task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let state = shared.clone();
            let ack = send_ack.clone();
            let frontier = frontier.clone();
            let size = checkpoint.len();
            tokio::spawn(async move {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut prefix = [0; 5];
                if stream.peek(&mut prefix).await.unwrap_or(0) == 5 && &prefix == b"POST " {
                    let mut data = Vec::new();
                    let header_end = loop {
                        let mut chunk = [0; 8192];
                        let n = stream.read(&mut chunk).await.unwrap();
                        if n == 0 {
                            return;
                        }
                        data.extend_from_slice(&chunk[..n]);
                        if let Some(i) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                            break i + 4;
                        }
                    };
                    let headers = String::from_utf8_lossy(&data[..header_end]).to_ascii_lowercase();
                    let length: usize = headers
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length: "))
                        .unwrap()
                        .trim()
                        .parse()
                        .unwrap();
                    while data.len() < header_end + length {
                        let mut chunk = [0; 8192];
                        let n = stream.read(&mut chunk).await.unwrap();
                        if n == 0 {
                            return;
                        }
                        data.extend_from_slice(&chunk[..n]);
                    }
                    let header_text = String::from_utf8_lossy(&data[..header_end]);
                    let frontier = header_text
                        .lines()
                        .find_map(|l| l.strip_prefix("x-chat2-frontier: "))
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    let accepted = {
                        let mut st = state.lock().unwrap();
                        st.checkpoint_attempts += 1;
                        if st.checkpoint_attempts > 1 {
                            st.checkpoints
                                .push((data[header_end..header_end + length].to_vec(), frontier));
                            true
                        } else {
                            false
                        }
                    };
                    let reply = if accepted {
                        b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .as_slice()
                    } else {
                        b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".as_slice()
                    };
                    let _ = stream.write_all(reply).await;
                    return;
                }
                let Ok(ws) = tokio_tungstenite::accept_async(stream).await else {
                    return;
                };
                let (mut tx, mut rx) = ws.split();
                let (out, mut incoming) = mpsc::unbounded_channel();
                state.lock().unwrap().clients.push(out.clone());
                let writer = tokio::spawn(async move {
                    while let Some(bytes) = incoming.recv().await {
                        if tx.send(bytes.into()).await.is_err() {
                            break;
                        }
                    }
                });
                while let Some(Ok(message)) = rx.next().await {
                    let Some(frame) = decode(&message.into_data()) else {
                        continue;
                    };
                    let mut st = state.lock().unwrap();
                    let head = 42 + st.rows.len() as u64;
                    match frame.kind {
                        frame_type::HELLO => {
                            let _ = out.send(encode(frame_type::STATE,&serde_json::json!({"headSeq":head,"seqFloor":42,"checkpointSeq":42,"checkpointSize":size,"rowCount":st.rows.len(),"rowBytes":0}),&frontier));
                        }
                        frame_type::ROWS_REQ => {
                            let after = frame.header["after"].as_u64().unwrap();
                            for (i, (id, bytes)) in st.rows.iter().enumerate() {
                                let seq = 43 + i as u64;
                                if seq > after {
                                    let _ = out.send(encode(frame_type::ROW,&serde_json::json!({"seq":seq,"device":"writer","batchId":id}),bytes));
                                }
                            }
                            let _ = out.send(encode(
                                frame_type::ROWS_DONE,
                                &serde_json::json!({"headSeq":head}),
                                &[],
                            ));
                        }
                        frame_type::PUSH => {
                            let id = frame.header["batchId"].as_str().unwrap().to_string();
                            let seq = if let Some(seq) = st.ids.get(&id) {
                                *seq
                            } else {
                                let seq = 43 + st.rows.len() as u64;
                                st.ids.insert(id.clone(), seq);
                                st.rows.push((id.clone(), frame.payload.clone()));
                                let row = encode(
                                    frame_type::ROW,
                                    &serde_json::json!({"seq":seq,"device":"writer","batchId":id}),
                                    &frame.payload,
                                );
                                st.clients.retain(|c| c.send(row.clone()).is_ok());
                                seq
                            };
                            if ack.load(Ordering::SeqCst) {
                                let _ = out.send(encode(
                                    frame_type::ACK,
                                    &serde_json::json!({"batchId":id,"seq":seq}),
                                    &[],
                                ));
                            }
                        }
                        frame_type::PROBE => {
                            let _ = out.send(encode(
                                frame_type::PROBE_OK,
                                &serde_json::json!({"headSeq":head}),
                                &[],
                            ));
                        }
                        _ => {}
                    }
                }
                writer.abort();
            });
        }
    });
    (url, state, ack, task)
}
async fn wait(mut f: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(120), async {
        while !f() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("condition converges");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn disconnected_cleanup_is_durable_before_snapshot_debounce() {
    use zuse_engine::{DocHost, DocHostConfig};
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let config = || DocHostConfig {
        device_id: "writer".into(),
        default_harness: HarnessId::Codex,
        edge: Some(EdgeConfig::with_static_token("http://127.0.0.1:1", "test")),
    };
    let host = DocHost::new(store.clone(), config());
    let handle = host.open(CHAT).unwrap();
    let before = handle.doc().export_snapshot().unwrap();
    host.disconnect_edge();
    for i in 0..136 {
        handle
            .doc()
            .doc()
            .get_map("cleanup")
            .insert(&format!("chip-{i}"), "failed")
            .unwrap();
        handle.doc().doc().commit();
    }
    let expected = handle.doc().doc().oplog_vv();
    assert!(store.pending_chat_updates(CHAT).unwrap().len() >= 136);
    drop(handle);
    host.shutdown_workers().await;
    drop(host);
    // Crash shape: the durable update journal is newer than the last snapshot.
    store
        .save_snapshot_with_cursor(CHAT, &before, 42, 2)
        .unwrap();
    let reopened = DocHost::new(store.clone(), config());
    let handle = reopened.open(CHAT).unwrap();
    assert!(handle.doc().doc().oplog_vv().includes_vv(&expected));
    assert_eq!(handle.doc().doc().get_map("cleanup").len(), 136);
    drop(handle);
    reopened.shutdown_workers().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cold_outbox_is_published_after_restart_without_opening_the_chat() {
    use zuse_engine::{DocHost, DocHostConfig};
    let dir = tempfile::tempdir().unwrap();
    let doc = SessionDoc::init(CHAT).unwrap();
    let before = doc.doc().oplog_vv();
    let initial = doc.export_snapshot().unwrap();
    doc.doc()
        .get_text("body")
        .insert(0, "durable cold work")
        .unwrap();
    doc.doc().commit();
    {
        let store = DocsStore::open(dir.path()).unwrap();
        store
            .save_snapshot_with_cursor(CHAT, &initial, 42, 2)
            .unwrap();
        store.initialize_chat_outbox(CHAT, &[]).unwrap();
        store
            .enqueue_chat_update(
                CHAT,
                "cold-batch",
                &doc.doc().export(ExportMode::updates(&before)).unwrap(),
            )
            .unwrap();
    }
    let (url, room, acks, server) = relay(initial).await;
    acks.store(true, Ordering::SeqCst);
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let host = DocHost::new(
        store.clone(),
        DocHostConfig {
            device_id: "writer".into(),
            default_harness: HarnessId::Mock,
            edge: Some(EdgeConfig::with_static_token(
                url.replacen("ws", "http", 1),
                "test",
            )),
        },
    );
    wait(|| room.lock().unwrap().ids.contains_key("cold-batch")).await;
    wait(|| !store.has_pending_chat_updates(CHAT).unwrap()).await;
    assert_eq!(room.lock().unwrap().ids.len(), 1);
    host.shutdown_workers().await;
    server.abort();
}
