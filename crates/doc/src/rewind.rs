//! Going back to an earlier message, on the shared document.
//!
//! Only the chat's own computer writes `messages`, so removing the rows there
//! is an ordinary change: every device, also one that was offline or runs an
//! older version, merges it and ends up with the same history.

use loro::{LoroValue, ToJson};
use zuse_protocol::rewind::RewindMark;

use crate::schema::{DocError, SessionDoc, SessionMessageEntry, decode_entry_json, push_entry};

const MARK: &str = "rewind";

impl SessionDoc {
    /// The last rewind, until something new is sent.
    pub fn rewind(&self) -> Option<RewindMark> {
        let loro::ValueOrContainer::Value(LoroValue::String(value)) =
            self.doc().get_map("meta").get(MARK)?
        else {
            return None;
        };
        let mark: RewindMark = serde_json::from_str(&value).ok()?;
        mark.undoable(self.last_entry_id().as_deref())
            .then_some(mark)
    }

    pub fn set_rewind(&self, mark: Option<&RewindMark>) -> Result<(), DocError> {
        let writing = self.writing();
        self.write_mark(mark)?;
        self.commit(writing);
        Ok(())
    }

    /// Remove every message from position `from` on and leave `mark`, as one
    /// change. No reply may be streaming.
    pub fn remove_messages(&self, from: usize, mark: &RewindMark) -> Result<(), DocError> {
        let writing = self.writing();
        let messages = self.doc().get_list("messages");
        messages.delete(from, messages.len().saturating_sub(from))?;
        self.write_mark(Some(mark))?;
        self.commit(writing);
        Ok(())
    }

    /// Put removed messages back at the end and clear the mark, as one change.
    pub fn return_messages(&self, entries: &[SessionMessageEntry]) -> Result<(), DocError> {
        let writing = self.writing();
        let messages = self.doc().get_list("messages");
        for entry in entries {
            push_entry(&messages, entry)?;
        }
        self.write_mark(None)?;
        self.commit(writing);
        Ok(())
    }

    /// Where the message `id` is, counting rows no reader can decode too.
    pub fn message_position(&self, id: &str) -> Option<usize> {
        let _steps = self.reading();
        let messages = self.doc().get_list("messages");
        (0..messages.len()).rev().find(|index| {
            messages
                .get(*index)
                .and_then(|row| decode_entry_json(row.get_deep_value().to_json_value()).ok())
                .is_some_and(|entry| entry.id == id)
        })
    }

    fn write_mark(&self, mark: Option<&RewindMark>) -> Result<(), DocError> {
        let meta = self.doc().get_map("meta");
        match mark {
            Some(mark) => meta.insert(MARK, serde_json::to_string(mark)?)?,
            None if meta.get(MARK).is_some() => meta.delete(MARK)?,
            None => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parts::{MessagePart, MessageStatus};
    use crate::schema::MessageRole;
    use loro::ExportMode;

    fn entry(id: &str, role: MessageRole) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.into(),
            role,
            parts: vec![MessagePart::Text {
                id: "t0".into(),
                text: format!("text of {id}"),
            }],
            created_at: 1,
            device_id: "host".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        }
    }

    fn chat() -> SessionDoc {
        let doc = SessionDoc::init("chat").unwrap();
        for (id, role) in [
            ("u1", MessageRole::User),
            ("a1", MessageRole::Assistant),
            ("u2", MessageRole::User),
            ("a2", MessageRole::Assistant),
        ] {
            doc.push_message(&entry(id, role)).unwrap();
        }
        doc
    }

    fn ids(doc: &SessionDoc) -> Vec<String> {
        doc.read_entries()
            .unwrap()
            .into_iter()
            .map(|entry| entry.id)
            .collect()
    }

    fn mark(after: Option<&str>) -> RewindMark {
        RewindMark {
            id: "r".into(),
            after: after.map(Into::into),
            removed: 1,
            files: false,
        }
    }

    fn sync(from: &SessionDoc, to: &SessionDoc) {
        let changes = from
            .doc()
            .export(ExportMode::updates(&to.doc().oplog_vv()))
            .unwrap();
        to.changing(|doc| doc.import(&changes)).unwrap();
    }

    #[test]
    fn a_device_that_was_offline_ends_up_with_the_same_history() {
        let host = chat();
        let phone = SessionDoc::from_doc(host.doc().fork());
        let at = host.message_position("u2").unwrap();
        host.remove_messages(at, &mark(Some("a1"))).unwrap();
        host.push_message(&entry("u3", MessageRole::User)).unwrap();
        // The phone queued a command meanwhile; it never writes messages.
        phone.doc().get_list("commands").push("queued").unwrap();
        phone.doc().commit();
        sync(&host, &phone);
        sync(&phone, &host);
        assert_eq!(ids(&host), ["u1", "a1", "u3"]);
        assert_eq!(ids(&phone), ids(&host));
        assert_eq!(host.doc().get_list("commands").len(), 1);
    }

    #[test]
    fn undo_returns_every_row_and_clears_the_mark() {
        let doc = chat();
        let before = doc.read_entries().unwrap();
        doc.remove_messages(2, &mark(Some("a1"))).unwrap();
        assert_eq!(doc.rewind(), Some(mark(Some("a1"))));
        doc.return_messages(&before[2..]).unwrap();
        assert_eq!(doc.read_entries().unwrap(), before);
        assert_eq!(doc.rewind(), None);
    }

    #[test]
    fn the_mark_is_gone_once_something_is_sent() {
        let doc = chat();
        doc.remove_messages(0, &mark(None)).unwrap();
        assert!(doc.rewind().is_some());
        doc.push_message(&entry("u9", MessageRole::User)).unwrap();
        assert_eq!(doc.rewind(), None);
    }

    #[test]
    fn a_rebuilt_document_can_still_undo() {
        let doc = chat();
        doc.remove_messages(2, &mark(Some("a1"))).unwrap();
        let thin = crate::rebuild::rebuild_thin_doc(&doc).unwrap().doc;
        assert_eq!(thin.rewind(), Some(mark(Some("a1"))));
    }
}
