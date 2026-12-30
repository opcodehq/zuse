//! Turns one chat into sealed frames: a snapshot, then what changed since.
use super::{present::Presenter, seal::Sealer};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::Arc};
use uuid::Uuid;
use zuse_model::{
    SessionMessageEntry,
    transcript_delta::{TranscriptFrame, diff_transcript},
};
use zuse_protocol::shared_chats::{Header, Kind, MAX_FRAME};

/// Messages in one snapshot, before compression. A longer chat starts at the
/// oldest message that still fits.
const BUDGET: usize = 6 * 1024 * 1024;

/// What the page shows around the messages.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct About {
    pub title: String,
    pub agent: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Body<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    chat: Option<&'a About>,
    /// Older messages were left out.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    cut: bool,
    #[serde(flatten)]
    frame: &'a TranscriptFrame,
}

/// What is new for viewers since the last frame.
pub(super) struct Change {
    frame: TranscriptFrame,
    renamed: bool,
}

pub(super) struct Sender {
    sealer: Sealer,
    presenter: Presenter,
    stream: [u8; 8],
    seq: u64,
    about: About,
    /// The chat as it was last taken in, and what viewers have of it.
    source: Arc<Vec<SessionMessageEntry>>,
    shown: Vec<SessionMessageEntry>,
    /// The first message shown, when older ones were left out.
    from: Option<String>,
    budget: usize,
}

impl Sender {
    pub(super) fn new(share: Uuid, secret: &str) -> anyhow::Result<Self> {
        Ok(Self {
            sealer: Sealer::new(share, secret)?,
            presenter: Presenter::new(),
            stream: chrono::Utc::now().timestamp_millis().to_be_bytes(),
            seq: 0,
            about: About::default(),
            source: Arc::default(),
            shown: Vec::new(),
            from: None,
            budget: BUDGET,
        })
    }

    /// Only messages that changed are worked out again.
    fn present(&self, source: &[SessionMessageEntry]) -> Vec<SessionMessageEntry> {
        let first = |entries: &[SessionMessageEntry]| {
            self.from
                .as_ref()
                .and_then(|id| entries.iter().position(|entry| &entry.id == id))
                .unwrap_or(0)
        };
        let before: HashMap<&str, _> = self.source[first(&self.source)..]
            .iter()
            .zip(&self.shown)
            .map(|(source, shown)| (source.id.as_str(), (source, shown)))
            .collect();
        source[first(source)..]
            .iter()
            .map(|entry| match before.get(entry.id.as_str()) {
                Some((same, shown)) if *same == entry => (*shown).clone(),
                _ => self.presenter.entry(entry),
            })
            .collect()
    }

    /// Takes in the chat as it is now, and says what changed for viewers.
    pub(super) fn advance(
        &mut self,
        source: Arc<Vec<SessionMessageEntry>>,
        about: About,
    ) -> Option<Change> {
        let about = About {
            title: self.presenter.title(&about.title),
            ..about
        };
        let next = self.present(&source);
        let frame = diff_transcript(&self.shown, &next);
        let renamed = about != self.about;
        self.source = source;
        if frame.is_empty_delta() && !renamed {
            return None;
        }
        self.shown = next;
        self.about = about;
        self.seq += 1;
        Some(Change { frame, renamed })
    }
    /// The frame that brings viewers from the last one to now.
    pub(super) fn frame(&mut self, change: Change) -> anyhow::Result<Vec<u8>> {
        if matches!(change.frame, TranscriptFrame::Reset { .. }) {
            return self.snapshot();
        }
        let body = serde_json::to_vec(&Body {
            chat: change.renamed.then_some(&self.about),
            cut: false,
            frame: &change.frame,
        })?;
        let sealed = self.seal(Kind::Delta, &body)?;
        if sealed.len() > MAX_FRAME {
            return self.snapshot();
        }
        Ok(sealed)
    }
    pub(super) fn seq(&self) -> u64 {
        self.seq
    }

    /// The whole chat as of the last [`Self::advance`].
    pub(super) fn snapshot(&mut self) -> anyhow::Result<Vec<u8>> {
        loop {
            self.fit();
            let body = self.body()?;
            let sealed = self.seal(Kind::Snapshot, &body)?;
            if sealed.len() <= MAX_FRAME || self.shown.len() <= 1 {
                anyhow::ensure!(
                    sealed.len() <= MAX_FRAME,
                    "One message is too large to share"
                );
                return Ok(sealed);
            }
            // It compressed worse than most chats do.
            self.budget /= 2;
        }
    }

    fn fit(&mut self) {
        let size = |entry| serde_json::to_vec(entry).map_or(0, |bytes| bytes.len());
        if self.shown.iter().map(size).sum::<usize>() <= self.budget {
            return;
        }
        // Leaves room to grow, so a long chat isn't cut again after each reply.
        let mut left = self.budget / 4 * 3;
        let keep = self
            .shown
            .iter()
            .rev()
            .take_while(|entry| {
                let size = size(entry);
                let fits = size <= left;
                left = left.saturating_sub(size);
                fits
            })
            .count()
            .max(1);
        if keep < self.shown.len() {
            self.shown.drain(..self.shown.len() - keep);
            self.from = self.shown.first().map(|entry| entry.id.clone());
            // Not what viewers of the previous frames have.
            self.seq += 1;
        }
    }

    fn body(&self) -> anyhow::Result<Vec<u8>> {
        Ok(serde_json::to_vec(&Body {
            chat: Some(&self.about),
            cut: self.from.is_some(),
            frame: &TranscriptFrame::reset(&self.shown),
        })?)
    }
    /// Names what a snapshot would say now, to tell whether a kept copy is
    /// still right without sending it again.
    pub(super) fn fingerprint(&self) -> anyhow::Result<String> {
        Ok(format!("{:x}", Sha256::digest(self.body()?)))
    }

    fn seal(&self, kind: Kind, body: &[u8]) -> anyhow::Result<Vec<u8>> {
        self.sealer.seal(
            Header {
                kind,
                stream: self.stream,
                seq: self.seq,
            },
            body,
        )
    }
    #[cfg(test)]
    pub(super) fn open(&self, frame: &[u8]) -> (Header, serde_json::Value) {
        self.sealer.open(frame).unwrap()
    }
    #[cfg(test)]
    pub(super) fn with_budget(mut self, budget: usize) -> Self {
        self.budget = budget;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_model::{MessagePart, MessageRole, MessageStatus};

    fn message(id: &str, text: &str) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.into(),
            role: MessageRole::Assistant,
            parts: vec![MessagePart::Text {
                id: "t".into(),
                text: text.into(),
            }],
            created_at: 1,
            device_id: "d".into(),
            status: Some(MessageStatus::Streaming),
            continuation_of: None,
            duration_ms: None,
        }
    }
    fn about(title: &str) -> About {
        About {
            title: title.into(),
            ..Default::default()
        }
    }
    fn update(
        sender: &mut Sender,
        chat: &[SessionMessageEntry],
        title: &str,
    ) -> Option<(Vec<u8>, Header, serde_json::Value)> {
        let change = sender.advance(Arc::new(chat.to_vec()), about(title))?;
        let frame = sender.frame(change).unwrap();
        let (header, body) = sender.open(&frame);
        Some((frame, header, body))
    }
    fn sender() -> Sender {
        Sender::new(Uuid::new_v4(), &super::super::seal::random().unwrap()).unwrap()
    }

    #[test]
    fn a_reply_is_sent_as_it_grows_not_again_and_again() {
        let mut sender = sender();
        // Real prose doesn't compress to nothing.
        let long: String = (0..4000).map(|n| format!("{:x} ", n * 7919)).collect();
        let old: Vec<_> = (0..4).map(|n| message(&format!("m{n}"), &long)).collect();
        let mut chat = old.clone();
        chat.push(message("new", "Hel"));
        let (_, header, body) = update(&mut sender, &chat, "One").unwrap();
        assert_eq!((header.kind, header.seq), (Kind::Snapshot, 1));
        assert_eq!(body["chat"]["title"], "One");
        assert_eq!(body["reset"].as_array().unwrap().len(), 5);

        *chat.last_mut().unwrap() = message("new", "Hello");
        let (grown, header, body) = update(&mut sender, &chat, "One").unwrap();
        assert_eq!((header.kind, header.seq), (Kind::Delta, 2));
        assert_eq!(body["append"][0]["text"], "lo");
        assert!(body.get("chat").is_none());
        assert!(grown.len() < 250, "{} bytes for two letters", grown.len());

        assert!(update(&mut sender, &chat, "One").is_none());
        let (_, _, body) = update(&mut sender, &chat, "Two").unwrap();
        assert_eq!(body["chat"]["title"], "Two");
        // The same place as the last change, so viewers needn't be sent it.
        let same = sender.snapshot().unwrap();
        assert_eq!(sender.open(&same).0.seq, 3);
    }

    #[test]
    fn a_chat_that_is_too_long_starts_later_and_says_so() {
        let mut sender = sender().with_budget(3000);
        let mut chat: Vec<_> = (0..10)
            .map(|n| message(&format!("m{n}"), &"x".repeat(800)))
            .collect();
        let (_, _, body) = update(&mut sender, &chat, "").unwrap();
        let first = body["reset"][0]["id"].clone();
        assert_eq!(body["cut"], true);
        assert!(body["reset"].as_array().unwrap().len() < 5);
        // Later changes count from the same first message.
        chat.push(message("m10", &"new".repeat(500)));
        let (_, header, body) = update(&mut sender, &chat, "").unwrap();
        assert_eq!(header.kind, Kind::Delta);
        assert_eq!(body["upsert"][0]["entry"]["id"], "m10");
        // Once it outgrows a snapshot again, that starts later still, at a
        // place of its own.
        let whole = sender.snapshot().unwrap();
        let (whole, body) = sender.open(&whole);
        assert_ne!(body["reset"][0]["id"], first);
        assert!(whole.seq > header.seq);
    }
}
