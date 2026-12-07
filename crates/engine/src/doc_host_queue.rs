//! The chat queue's store on a local host: rows on the session doc, versioned
//! by a hash of their text. Callers hold the handle's drain lock around verbs
//! that gate or take rows.
use zuse_doc::{DocError, QueuedMessage};
use zuse_protocol::chat_queue::{QueueDeliveryGate, QueueStore, QueuedText, Row};

use super::{ChatDocHandle, QUEUE_EDIT_LEASE_MS, lock, queue_text_hash};

pub(super) struct DocQueue<'a> {
    handle: &'a ChatDocHandle,
    now: i64,
}

impl<'a> DocQueue<'a> {
    pub(super) fn new(handle: &'a ChatDocHandle) -> Self {
        Self {
            handle,
            now: crate::now_ms(),
        }
    }

    fn view(item: QueuedMessage) -> Row<QueuedMessage> {
        Row {
            id: item.id.clone(),
            text: item.text.clone(),
            attachments: item.attachments.clone(),
            version: queue_text_hash(&item.text),
            gate: item.delivery_gate.clone(),
            stored: item,
        }
    }
}

impl QueueStore for DocQueue<'_> {
    type Stored = QueuedMessage;
    type Edit = QueuedText;
    type NewRow = QueuedMessage;
    type Error = DocError;
    const LEASE_MS: i64 = QUEUE_EDIT_LEASE_MS;

    async fn row(&mut self, id: &str) -> Result<Option<Row<QueuedMessage>>, DocError> {
        Ok(self
            .handle
            .doc
            .read_queue()?
            .into_iter()
            .find(|item| item.id == id)
            .map(Self::view))
    }

    async fn head(&mut self) -> Result<Option<Row<QueuedMessage>>, DocError> {
        Ok(self
            .handle
            .doc
            .read_queue()?
            .into_iter()
            .next()
            .map(Self::view))
    }

    fn lease_key(&self, _id: &str, token: &str) -> String {
        token.into()
    }

    async fn set_gate(
        &mut self,
        id: &str,
        gate: Option<&QueueDeliveryGate>,
    ) -> Result<bool, DocError> {
        self.handle.doc.set_queued_delivery_gate(id, gate)
    }

    /// Empty text drops the row: emptying the box is how you say "drop it".
    async fn replace(
        &mut self,
        id: &str,
        edit: QueuedText,
        release: bool,
    ) -> Result<bool, DocError> {
        if edit.text.trim().is_empty() {
            return self.remove(id).await;
        }
        if release {
            self.handle.doc.finish_queued_edit_with_attachments(
                id,
                Some(&edit.text),
                edit.attachments.as_deref(),
                self.now,
            )
        } else {
            self.handle.doc.set_queued_text(id, &edit.text, self.now)
        }
    }

    async fn remove(&mut self, id: &str) -> Result<bool, DocError> {
        let removed = self.handle.doc.remove_queued(id)?;
        if removed {
            self.handle.doc.set_queued_run_request(id, None)?;
            lock(&self.handle.held_sends).remove(id);
        }
        Ok(removed)
    }

    async fn move_to(&mut self, id: &str, index: usize) -> Result<bool, DocError> {
        self.handle.doc.move_queued(id, index)
    }

    async fn append(&mut self, row: QueuedMessage) -> Result<(), DocError> {
        self.handle.doc.push_queued(&row)
    }

    async fn paused(&mut self) -> Result<bool, DocError> {
        Ok(self.handle.queue_paused())
    }

    async fn set_paused(&mut self, paused: bool) -> Result<(), DocError> {
        self.handle.set_queue_paused(paused);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_protocol::chat_queue::{ready, scenarios};

    impl scenarios::Fixture for DocQueue<'_> {
        fn new_row(&mut self, text: &str, attachments: &[&str]) -> (String, QueuedMessage) {
            let id = crate::new_id();
            let mut row = QueuedMessage::new(id.clone(), text, "device-a");
            row.attachments = attachments.iter().map(|path| (*path).into()).collect();
            (id, row)
        }
        fn edit(text: &str, attachments: &[&str]) -> QueuedText {
            QueuedText {
                text: text.into(),
                attachments: Some(attachments.iter().map(|path| (*path).into()).collect()),
            }
        }
        async fn claim(&mut self, id: &str) {
            self.handle
                .doc
                .take_queued(id)
                .unwrap()
                .expect("the drain takes an open row");
        }
        async fn order(&mut self) -> Vec<String> {
            let queue = self.handle.doc.read_queue().unwrap();
            queue.into_iter().map(|item| item.id).collect()
        }
    }

    #[tokio::test]
    async fn the_scenarios_hold_for_the_session_doc() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = std::sync::Arc::new(zuse_sync::DocsStore::open(dir.path()).expect("store"));
        let host = super::super::DocHost::new(
            store,
            super::super::DocHostConfig {
                device_id: "device-a".into(),
                default_harness: zuse_protocol::HarnessId::Mock,
                edge: None,
            },
        );
        for scenario in scenarios::ALL {
            let handle = host.open_local(&format!("{scenario:?}")).unwrap();
            ready(scenario.run(&mut DocQueue::new(&handle)));
        }
    }
}
