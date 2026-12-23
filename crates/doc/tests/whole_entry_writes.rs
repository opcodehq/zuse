//! A reader on another thread never meets a half-written message: an entry
//! without its status or parts, or a row that drops out of the transcript
//! because one of its parts has no id yet.

use std::sync::Arc;

use zuse_doc::{
    MessagePart, MessageRole, MessageStatus, SegmentWriter, SessionDoc, SessionMessageEntry,
};

const ROUNDS: usize = 1500;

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
