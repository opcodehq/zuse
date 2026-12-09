//! An in-memory queue store for tests. Versions are revisions, as on the
//! cloud server; the session doc store versions by text instead.
use super::{QueueDeliveryGate, QueueStore, QueuedText, Row, scenarios::Fixture};

#[derive(Debug, Clone)]
struct Item {
    id: String,
    text: String,
    attachments: Vec<String>,
    revision: i64,
    gate: Option<QueueDeliveryGate>,
}

#[derive(Debug, Default)]
pub struct MemoryQueue {
    items: Vec<Item>,
    paused: bool,
    next_id: u64,
}

impl MemoryQueue {
    fn index(&self, id: &str) -> Option<usize> {
        self.items.iter().position(|item| item.id == id)
    }
    fn view(item: &Item) -> Row<()> {
        Row {
            id: item.id.clone(),
            text: item.text.clone(),
            attachments: item.attachments.clone(),
            version: item.revision.to_string(),
            gate: item.gate.clone(),
            stored: (),
        }
    }
}

impl QueueStore for MemoryQueue {
    type Stored = ();
    type Edit = QueuedText;
    type NewRow = (String, QueuedText);
    type Error = std::convert::Infallible;
    const LEASE_MS: i64 = 30_000;

    async fn row(&mut self, id: &str) -> Result<Option<Row<()>>, Self::Error> {
        Ok(self.index(id).map(|at| Self::view(&self.items[at])))
    }
    async fn head(&mut self) -> Result<Option<Row<()>>, Self::Error> {
        Ok(self.items.first().map(Self::view))
    }
    fn lease_key(&self, _id: &str, token: &str) -> String {
        token.into()
    }
    async fn set_gate(
        &mut self,
        id: &str,
        gate: Option<&QueueDeliveryGate>,
    ) -> Result<bool, Self::Error> {
        let Some(at) = self.index(id) else {
            return Ok(false);
        };
        self.items[at].gate = gate.cloned();
        Ok(true)
    }
    async fn replace(
        &mut self,
        id: &str,
        edit: QueuedText,
        release: bool,
    ) -> Result<bool, Self::Error> {
        let Some(at) = self.index(id) else {
            return Ok(false);
        };
        let item = &mut self.items[at];
        item.text = edit.text;
        if let Some(attachments) = edit.attachments {
            item.attachments = attachments;
        }
        item.revision += 1;
        if release {
            item.gate = None;
        }
        Ok(true)
    }
    async fn remove(&mut self, id: &str) -> Result<bool, Self::Error> {
        let Some(at) = self.index(id) else {
            return Ok(false);
        };
        self.items.remove(at);
        Ok(true)
    }
    async fn move_to(&mut self, id: &str, index: usize) -> Result<bool, Self::Error> {
        let Some(from) = self.index(id) else {
            return Ok(false);
        };
        let to = index.min(self.items.len() - 1);
        if from == to {
            return Ok(false);
        }
        let item = self.items.remove(from);
        self.items.insert(to, item);
        Ok(true)
    }
    async fn append(&mut self, (id, content): (String, QueuedText)) -> Result<(), Self::Error> {
        self.items.push(Item {
            id,
            text: content.text,
            attachments: content.attachments.unwrap_or_default(),
            revision: 1,
            gate: None,
        });
        Ok(())
    }
    async fn paused(&mut self) -> Result<bool, Self::Error> {
        Ok(self.paused)
    }
    async fn set_paused(&mut self, paused: bool) -> Result<(), Self::Error> {
        self.paused = paused;
        Ok(())
    }
}

impl Fixture for MemoryQueue {
    fn new_row(&mut self, text: &str, attachments: &[&str]) -> (String, Self::NewRow) {
        self.next_id += 1;
        let id = format!("row-{}", self.next_id);
        (id.clone(), (id, Self::edit(text, attachments)))
    }
    fn edit(text: &str, attachments: &[&str]) -> QueuedText {
        QueuedText {
            text: text.into(),
            attachments: Some(attachments.iter().map(|path| (*path).into()).collect()),
        }
    }
    async fn claim(&mut self, id: &str) {
        let at = self.index(id).expect("claimed row exists");
        self.items.remove(at);
    }
    async fn order(&mut self) -> Vec<String> {
        self.items.iter().map(|item| item.id.clone()).collect()
    }
}
