//! Presentation windows bound initial network traffic, never durable history.
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct History {
    pub history_has_more: bool,
    pub history_total: usize,
    pub history_rows: usize,
    pub history_next_anchor: Option<String>,
}

#[derive(serde::Serialize)]
pub(super) struct Envelope {
    #[serde(flatten)]
    pub update: zuse_doc::TranscriptUpdate,
    #[serde(rename = "historyResumed", skip_serializing_if = "std::ops::Not::not")]
    pub history_resumed: bool,
    /// Said once, with the first frame: finished tool calls come in short.
    #[serde(rename = "stepsSummarized", skip_serializing_if = "std::ops::Not::not")]
    pub steps_summarized: bool,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub history: Option<History>,
}

pub(super) struct Window {
    rows: usize,
    bytes: usize,
    anchor: Option<String>,
    anchor_index: Option<usize>,
    previous_anchor: Option<String>,
    resume: Option<zuse_model::TranscriptResume>,
    summarize: bool,
}
impl Window {
    pub fn new(rows: usize, bytes: usize) -> Self {
        Self {
            rows: rows.max(1),
            bytes: bytes.max(1),
            anchor: None,
            anchor_index: None,
            previous_anchor: None,
            resume: None,
            summarize: false,
        }
    }
    pub fn with_anchor(mut self, anchor: Option<String>) -> Self {
        self.anchor = anchor;
        self
    }

    pub fn with_resume(mut self, resume: Option<zuse_model::TranscriptResume>) -> Self {
        self.resume = resume;
        self
    }
    /// Sends finished tool calls in short; the viewer reads one in full when it opens it.
    pub fn summarizing_steps(mut self, summarize: bool) -> Self {
        self.summarize = summarize;
        self
    }
    pub fn summarizes(&self) -> bool {
        self.summarize
    }
    /// An entry's size as this viewer receives it.
    fn size(&self, entry: &zuse_doc::SessionMessageEntry) -> usize {
        if self.summarize {
            serde_json::to_vec(&zuse_model::step_summary::summarize_steps(entry))
        } else {
            serde_json::to_vec(entry)
        }
        .map_or(0, |value| value.len())
    }
    pub fn resume_frame(
        &mut self,
        entries: &[zuse_doc::SessionMessageEntry],
    ) -> Option<zuse_doc::TranscriptFrame> {
        self.resume.take()?.frame(entries)
    }

    pub fn project(
        &mut self,
        source: crate::doc_host::TranscriptSnapshot,
    ) -> (crate::doc_host::TranscriptSnapshot, History) {
        let entries = &source.entries;
        // Keep the first visible entry anchored while new replies arrive.
        // A rolling tail would remove content underneath someone scrolling.
        let cached = self.anchor_index.filter(|&index| {
            entries
                .get(index)
                .is_some_and(|entry| Some(&entry.id) == self.anchor.as_ref())
        });
        let start = cached
            .or_else(|| {
                self.anchor
                    .as_ref()
                    .and_then(|id| entries.iter().position(|entry| &entry.id == id))
            })
            .unwrap_or_else(|| {
                let mut start = entries.len();
                let mut bytes = 0usize;
                for entry in entries.iter().rev().take(self.rows) {
                    let size = self.size(entry);
                    if start < entries.len() && bytes.saturating_add(size) > self.bytes {
                        break;
                    }
                    bytes = bytes.saturating_add(size);
                    start -= 1;
                }
                start
            });
        self.anchor = entries.get(start).map(|entry| entry.id.clone());
        self.anchor_index = Some(start);
        let mut previous = start;
        let mut previous_bytes = 0usize;
        if cached.is_none() {
            for entry in entries[..start].iter().rev().take(32) {
                let size = self.size(entry);
                if previous < start && previous_bytes.saturating_add(size) > 64 * 1024 {
                    break;
                }
                previous_bytes = previous_bytes.saturating_add(size);
                previous -= 1;
            }
            self.previous_anchor = (start > 0).then(|| entries[previous].id.clone());
        }
        let history = History {
            history_has_more: start > 0,
            history_total: entries.len(),
            history_rows: entries.len() - start,
            history_next_anchor: self.previous_anchor.clone(),
        };
        let entries = if self.summarize {
            Arc::new(
                entries[start..]
                    .iter()
                    .map(zuse_model::step_summary::summarize_steps)
                    .collect(),
            )
        } else if start == 0 {
            source.entries
        } else {
            Arc::new(entries[start..].to_vec())
        };
        (
            crate::doc_host::TranscriptSnapshot {
                entries,
                replay_baseline: source.replay_baseline,
            },
            history,
        )
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use futures::StreamExt;

    fn snapshot(count: usize) -> crate::doc_host::TranscriptSnapshot {
        let entries: Vec<_> = (0..count)
            .map(|index| zuse_doc::SessionMessageEntry {
                id: format!("message-{index}"),
                role: zuse_doc::MessageRole::Assistant,
                parts: vec![zuse_doc::MessagePart::Text {
                    id: "text".into(),
                    text: "本🦀 fixture ".repeat(100),
                }],
                created_at: index as i64,
                device_id: "host".into(),
                status: Some(zuse_doc::MessageStatus::Complete),
                continuation_of: None,
                duration_ms: None,
            })
            .collect();
        let baseline = zuse_doc::TranscriptBaseline::capture(&entries);
        crate::doc_host::TranscriptSnapshot {
            entries: Arc::new(entries),
            replay_baseline: Arc::new(baseline),
        }
    }

    #[test]
    fn earlier_page_anchors_reach_every_message_including_oversized_entries() {
        let mut full = snapshot(100);
        let entries = Arc::make_mut(&mut full.entries);
        entries[50].parts = vec![zuse_doc::MessagePart::Text {
            id: "large".into(),
            text: "large 🦀 ".repeat(20_000),
        }];
        let mut anchor = None;
        let mut previous_count = 0;
        loop {
            let (visible, history) = Window::new(32, 64 * 1024)
                .with_anchor(anchor)
                .project(full.clone());
            assert!(visible.entries.len() > previous_count);
            assert_eq!(
                visible.entries.as_slice(),
                &full.entries[100 - visible.entries.len()..]
            );
            if !history.history_has_more {
                assert_eq!(visible.entries, full.entries);
                assert!(history.history_next_anchor.is_none());
                break;
            }
            previous_count = visible.entries.len();
            anchor = history.history_next_anchor;
            assert!(anchor.is_some());
        }
    }
}
