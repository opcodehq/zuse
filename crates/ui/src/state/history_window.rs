//! Native presentation windows. Provider and durable document history stay complete.
use super::*;

#[derive(Clone, Default)]
pub(super) struct NativeHistory {
    pub generation: uuid::Uuid,
    pub loading: bool,
    has_more: bool,
    next_anchor: Option<String>,
}

#[derive(Clone)]
pub(super) struct HistoryFrame {
    pub resumed: bool,
    has_more: Option<bool>,
    next_anchor: Option<String>,
}
impl HistoryFrame {
    pub fn parse(value: &serde_json::Value, resume_requested: bool) -> Self {
        Self {
            resumed: resume_requested && value["historyResumed"] == true,
            has_more: value["historyHasMore"].as_bool(),
            next_anchor: value["historyNextAnchor"].as_str().map(str::to_owned),
        }
    }
    pub fn validate_opening(&self, opening: bool, frame: &TranscriptFrame) -> Result<(), String> {
        if opening && !self.resumed && !matches!(frame, TranscriptFrame::Reset { .. }) {
            Err("host omitted the initial transcript snapshot".into())
        } else {
            Ok(())
        }
    }
}
impl NativeHistory {
    pub fn receive(&mut self, frame: &HistoryFrame, opening: bool) -> bool {
        let before = (self.loading, self.has_more, self.next_anchor.clone());
        self.loading = false;
        if opening || frame.resumed || frame.has_more.is_some() {
            self.has_more = frame.has_more.unwrap_or(false);
            self.next_anchor = frame.next_anchor.clone();
        }
        before != (self.loading, self.has_more, self.next_anchor.clone())
    }
}

pub(super) struct WatchSeed {
    history: NativeHistory,
    first: Option<String>,
    entries: Vec<SessionMessageEntry>,
    prepared: Option<Arc<crate::transcript::PreparedTranscript>>,
}
impl WatchSeed {
    pub fn capture(
        history: &NativeHistory,
        entries: &[SessionMessageEntry],
        prepared: Option<Arc<crate::transcript::PreparedTranscript>>,
    ) -> Self {
        // Copying and hashing a retained whale on the UI thread would defeat
        // paging. Normal opening windows are small; large views get a reset.
        let resumable = entries.len() <= 2048
            && entries
                .iter()
                .map(|e| e.id.len() + e.parts.iter().map(|p| p.byte_len()).sum::<usize>())
                .sum::<usize>()
                <= 2 * 1024 * 1024;
        Self {
            history: history.clone(),
            first: entries.first().map(|e| e.id.clone()),
            entries: if resumable {
                entries.to_vec()
            } else {
                Vec::new()
            },
            prepared: if resumable { prepared } else { None },
        }
    }
    /// Hashing and construction of the preparation mirror run on the worker.
    pub fn prepare(
        self,
        chat_id: &str,
    ) -> (
        serde_json::Value,
        crate::transcript::TranscriptPreparation,
        bool,
    ) {
        let resume = zuse_model::TranscriptResume::capture(&self.entries);
        let requested = resume.is_some();
        let params = serde_json::json!({
            "chatId": chat_id,
            "openingTail": true, // older hosts keep their existing preview/full behavior
            "tailLimit": 32,
            "tailBytes": 64 * 1024,
            "tailAnchor": if self.history.loading { self.history.next_anchor } else { self.first },
            "resume": resume,
        });
        (
            params,
            crate::transcript::TranscriptPreparation::from_retained(self.entries, self.prepared),
            requested,
        )
    }
}

impl AppState {
    pub(crate) fn native_history_status(&self, doc: Option<&str>) -> Option<bool> {
        let history = match doc {
            Some(doc) => self.sub_history.get(doc)?,
            None => &self.transcript_history,
        };
        history.has_more.then_some(history.loading)
    }

    /// Extend the open chat's window back to `message` in one request. A host
    /// that no longer has it answers with its usual window.
    pub(crate) fn load_native_back_to(&mut self, message: String, cx: &mut Context<Self>) {
        if self.transcript_history.has_more && !self.transcript_history.loading {
            self.transcript_history.next_anchor = Some(message);
            self.load_earlier_native(None, cx);
        }
    }

    /// Whether the host has more, and how far back it was asked to go.
    #[cfg(test)]
    pub(crate) fn test_history(&mut self, has_more: bool) -> Option<String> {
        self.transcript_history.has_more = has_more;
        self.transcript_history.loading = false;
        self.transcript_history.next_anchor.take()
    }

    pub(crate) fn load_earlier_native(&mut self, doc: Option<&str>, cx: &mut Context<Self>) {
        let Some(handle) = self.engine.clone() else {
            return;
        };
        match doc {
            Some(doc) => {
                let Some(history) = self.sub_history.get_mut(doc) else {
                    return;
                };
                if !history.has_more || history.loading {
                    return;
                }
                history.loading = true;
                self.sub_watch_tasks.remove(doc);
                self.watch_subagent_doc(doc.to_owned(), cx);
            }
            None => {
                let Some(chat_id) = self.selected_chat.clone() else {
                    return;
                };
                let history = &mut self.transcript_history;
                if !history.has_more || history.loading {
                    return;
                }
                history.loading = true;
                history.generation = uuid::Uuid::new_v4();
                self.transcript_task = Some(super::spawn_transcript_watch(
                    cx,
                    handle,
                    chat_id,
                    history.generation,
                ));
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn entry(id: &str) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.into(),
            role: zuse_doc::MessageRole::User,
            parts: vec![zuse_doc::MessagePart::Text {
                id: "text".into(),
                text: "retained body".into(),
            }],
            created_at: 0,
            device_id: "test".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        }
    }
    #[test]
    fn native_open_page_reconnect_and_legacy_metadata() {
        let mut history = NativeHistory::default();
        let (params, _, resumed) = WatchSeed::capture(&history, &[], None).prepare("chat");
        assert_eq!(params["tailLimit"], 32);
        assert_eq!(params["tailBytes"], 65536);
        assert!(params["tailAnchor"].is_null());
        assert!(!resumed);
        history.receive(
            &HistoryFrame::parse(
                &serde_json::json!({
                    "historyHasMore":true,"historyNextAnchor":"older"
                }),
                false,
            ),
            true,
        );
        history.loading = true;
        let entries = vec![entry("current")];
        let (params, mut worker, resumed) =
            WatchSeed::capture(&history, &entries, None).prepare("chat");
        assert_eq!(params["tailAnchor"], "older");
        assert!(resumed);
        let hint: zuse_model::TranscriptResume =
            serde_json::from_value(params["resume"].clone()).unwrap();
        let expanded = vec![entry("older"), entry("current"), entry("new")];
        let frame = hint.frame(&expanded).unwrap();
        let update: zuse_doc::TranscriptUpdate =
            serde_json::from_value(serde_json::to_value(frame).unwrap()).unwrap();
        // A resumed preparation mirror must already have the retained middle.
        worker.prepare(&update).unwrap();
        history.receive(&HistoryFrame::parse(&serde_json::json!({"historyResumed":true,"historyHasMore":true,"historyNextAnchor":"even-older"}), true), true);
        assert!(!history.loading);
        let (params, _, _) = WatchSeed::capture(&history, &expanded, None).prepare("chat");
        assert_eq!(
            params["tailAnchor"], "older",
            "reconnect preserves the expanded window"
        );
        history.receive(&HistoryFrame::parse(&serde_json::json!({}), false), false);
        assert!(
            history.has_more,
            "ordinary deltas preserve pagination metadata"
        );
        history.receive(&HistoryFrame::parse(&serde_json::json!({}), false), true);
        assert!(
            !history.has_more,
            "legacy full reset clears paging metadata"
        );
    }
    #[test]
    fn native_rejects_unrequested_resume_and_does_not_copy_whales() {
        let delta = TranscriptFrame::Delta {
            upsert: vec![],
            append: vec![],
            remove: vec![],
            count: 0,
        };
        assert!(
            HistoryFrame::parse(&serde_json::json!({"historyResumed":true}), false)
                .validate_opening(true, &delta)
                .is_err()
        );
        assert!(
            HistoryFrame::parse(&serde_json::json!({"historyResumed":true}), true)
                .validate_opening(true, &delta)
                .is_ok()
        );
        let mut whale = entry("huge");
        whale.parts = vec![zuse_doc::MessagePart::Text {
            id: "text".into(),
            text: "x".repeat(3 * 1024 * 1024),
        }];
        let (params, _, requested) =
            WatchSeed::capture(&NativeHistory::default(), &[whale], None).prepare("chat");
        assert!(!requested);
        assert!(params["resume"].is_null());
        assert_eq!(
            params["tailAnchor"], "huge",
            "reset retains the loaded range"
        );
    }
}
