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

/// A review round's row changes after it was written. Doing so while another
/// thread writes a message must not publish that message's first half.
#[test]
fn updating_a_review_round_leaves_another_threads_message_whole() {
    let doc = Arc::new(SessionDoc::init("chat").unwrap());
    let row = |id: &str, part: MessagePart| SessionMessageEntry {
        id: id.into(),
        role: MessageRole::System,
        parts: vec![part],
        created_at: 1,
        device_id: "device".into(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    };
    let round = |round: u32| zuse_protocol::review_loop::ReviewRound {
        round,
        max_rounds: 5,
        reviewer: zuse_protocol::review_loop::Reviewer {
            harness: zuse_protocol::HarnessId::Codex,
            model: None,
            reasoning: None,
        },
        reviewer_chat_id: "reviewer".into(),
        state: zuse_protocol::review_loop::ReviewState::Reviewing,
        findings: round,
        notes: 0,
        detail: None,
    };
    doc.push_message(&row(
        "review",
        MessagePart::Review {
            id: "r0".into(),
            review: round(0),
        },
    ))
    .unwrap();

    // What subscribers, the database and sync are given, applied as they would.
    let published = Arc::new(Mutex::new(Vec::new()));
    let updates = published.clone();
    let _subscription = doc.doc().subscribe_local_update(Box::new(move |update| {
        updates.lock().unwrap().push(update.clone());
        true
    }));
    let before = doc.export_snapshot().unwrap();
    let writers: Vec<std::thread::JoinHandle<()>> = vec![
        {
            let doc = doc.clone();
            std::thread::spawn(move || {
                for n in 0..ROUNDS {
                    doc.push_message(&SessionMessageEntry {
                        id: format!("whole-{n}"),
                        role: MessageRole::User,
                        parts: vec![text("t0", "first line"), text("t1", "second line")],
                        created_at: 1,
                        device_id: "device".into(),
                        status: Some(MessageStatus::Complete),
                        continuation_of: None,
                        duration_ms: None,
                    })
                    .unwrap();
                }
            })
        },
        {
            let doc = doc.clone();
            std::thread::spawn(move || {
                for n in 1..=ROUNDS as u32 {
                    assert!(doc.update_review("review", &round(n)).unwrap());
                }
            })
        },
    ];
    let whole = |entries: Vec<SessionMessageEntry>| {
        for entry in entries {
            assert!(entry.status.is_some(), "{} has no status", entry.id);
            if entry.id.starts_with("whole-") {
                assert_eq!(entry.parts.len(), 2, "{} lost parts", entry.id);
            }
        }
    };
    while !writers.iter().all(|writer| writer.is_finished()) {
        whole(doc.read_entries().unwrap());
    }
    for writer in writers {
        writer.join().unwrap();
    }
    whole(doc.read_entries().unwrap());
    let copy = SessionDoc::from_doc(loro::LoroDoc::new());
    copy.doc().import(&before).unwrap();
    let published = published.lock().unwrap();
    assert_eq!(published.len(), ROUNDS * 2, "one update for each write");
    for update in published.iter() {
        copy.doc().import(update).unwrap();
        whole(copy.read_entries().unwrap());
    }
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
