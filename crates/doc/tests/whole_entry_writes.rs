//! A reader on another thread never meets a half-written message: an entry
//! without its status or parts, or a row that drops out of the transcript
//! because one of its parts has no id yet.

use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use zuse_doc::{
    MessagePart, MessageRole, MessageStatus, SegmentWriter, SessionDoc, SessionMessageEntry,
};

/// Every write waits for a read of all messages so far, so the cost grows with
/// the square of this.
const ROUNDS: usize = 300;

fn text(id: &str, text: &str) -> MessagePart {
    MessagePart::Text {
        id: id.into(),
        text: text.into(),
    }
}

#[test]
fn a_concurrent_reader_only_meets_whole_messages() {
    let doc = Arc::new(SessionDoc::init("chat").unwrap());
    let writer = {
        let doc = doc.clone();
        std::thread::spawn(move || {
            for round in 0..ROUNDS {
                // A finished message, written in one call.
                doc.push_message(&SessionMessageEntry {
                    id: format!("whole-{round}"),
                    role: MessageRole::User,
                    parts: vec![text("t0", "first line"), text("t1", "second line")],
                    created_at: 1,
                    device_id: "device".into(),
                    status: Some(MessageStatus::Complete),
                    continuation_of: None,
                    duration_ms: None,
                })
                .unwrap();
                // A streamed one: it begins empty and gains its parts.
                let mut stream =
                    SegmentWriter::begin(&doc, &format!("stream-{round}"), "device", 1).unwrap();
                let parts = vec![text("t0", "first line"), text("t1", "second line")];
                stream.sync(&parts[..1]).unwrap();
                stream.finish(&parts, MessageStatus::Complete).unwrap();
            }
        })
    };

    let mut seen = 0;
    let mut reads = 0;
    let mut check = |entries: Vec<SessionMessageEntry>| {
        reads += 1;
        assert!(
            entries.len() >= seen,
            "read {reads}: a message dropped out of the transcript ({seen} -> {})",
            entries.len()
        );
        seen = entries.len();
        for entry in &entries {
            assert!(
                entry.status.is_some(),
                "read {reads}: {} has no status",
                entry.id
            );
            if entry.id.starts_with("whole-") {
                assert_eq!(
                    entry.parts.len(),
                    2,
                    "read {reads}: {} lost parts",
                    entry.id
                );
            }
            for part in &entry.parts {
                let MessagePart::Text { text, .. } = part else {
                    panic!("read {reads}: {} has a part that is not text", entry.id);
                };
                assert!(
                    text == "first line" || text == "second line",
                    "read {reads}: {} has a part reading {text:?}",
                    entry.id
                );
            }
        }
    };
    while !writer.is_finished() {
        check(doc.read_entries().unwrap());
    }
    writer.join().unwrap();
    check(doc.read_entries().unwrap());
    assert_eq!(seen, ROUNDS * 2);
}

/// A change callback stores the change in a database. The transcript upload
/// reads the document inside a transaction on that same database, so a reader
/// that waits for a callback leaves each waiting for the other, and the store
/// gives up with "database is locked". Writers and exports waiting for their
/// turn must not block the reader either.
#[test]
fn a_reader_never_waits_for_a_change_callback() {
    let doc = Arc::new(SessionDoc::init("chat").unwrap());
    let message = |id: &str| SessionMessageEntry {
        id: id.into(),
        role: MessageRole::User,
        parts: vec![text("t0", "first line")],
        created_at: 1,
        device_id: "device".into(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    };
    let (entered_tx, entered) = mpsc::channel();
    let (read_tx, read) = mpsc::channel::<usize>();
    let (outcome_tx, outcome) = mpsc::channel();
    let first = Mutex::new(Some(read));
    let _subscription = doc.doc().subscribe_local_update(Box::new(move |_| {
        // Only the first change waits, as the store does for its lock.
        if let Some(read) = first.lock().unwrap().take() {
            entered_tx.send(()).unwrap();
            outcome_tx
                .send(read.recv_timeout(Duration::from_secs(3)))
                .unwrap();
        }
        true
    }));

    let spawn = |run: Box<dyn FnOnce(&SessionDoc) + Send>| {
        let doc = doc.clone();
        std::thread::spawn(move || run(&doc))
    };
    let (one, two) = (message("one"), message("two"));
    let mut threads = vec![spawn(Box::new(move |doc| doc.push_message(&one).unwrap()))];
    entered.recv_timeout(Duration::from_secs(10)).unwrap();
    threads.push(spawn(Box::new(move |doc| doc.push_message(&two).unwrap())));
    threads.push(spawn(Box::new(|doc| {
        doc.export_snapshot().unwrap();
    })));
    std::thread::sleep(Duration::from_millis(100));
    threads.push(spawn(Box::new(move |doc| {
        // The callback may have given up by now; the assert below says so.
        let _ = read_tx.send(doc.read_entries().unwrap().len());
    })));

    assert_eq!(
        outcome.recv_timeout(Duration::from_secs(10)).unwrap(),
        Ok(1),
        "the reader waited for the callback"
    );
    for thread in threads {
        thread.join().unwrap();
    }
    assert_eq!(doc.read_entries().unwrap().len(), 2);
}
