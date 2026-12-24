//! Scoped saved pages never become the execution watch's delta baseline.
use super::*;
use zuse_model::{SessionMessageEntry, TranscriptBaseline, TranscriptFrame, cloud::Head};

/// Capability failures are stable across RPC transports. Keep the original
/// fixed 401/403 display errors compatible with controllers predating typed errors.
/// The server refused this chat (403) or no longer has it. An unverified
/// session (401) is not a refusal: the token is refreshed, and a real
/// sign-out shows in the account status.
pub(super) fn access_revoked(error: &zuse_rpc::RpcError) -> bool {
    matches!(error, zuse_rpc::RpcError::Capability(code) if code == "workspace_access_denied" || code == "workspace_not_found")
        || matches!(error, zuse_rpc::RpcError::Failed(message) if message == "You do not have access to this workspace.")
}

#[derive(Clone, PartialEq, Eq)]
struct Projection {
    workspace: String,
    session: String,
    generation: i64,
    epoch: String,
    schema: u32,
    format: String,
}
impl Projection {
    fn of(head: &Head) -> Self {
        Self {
            workspace: head.workspace_id.clone(),
            session: head.session_id.clone(),
            generation: head.runtime_generation,
            epoch: head.cursor.epoch.clone(),
            schema: head.schema_version,
            format: head.payload_format.clone(),
        }
    }
}
/// A saved copy the chat takes in.
pub(super) struct Accepted {
    pub head: Head,
    /// Its computer was replaced: what is on screen is another history.
    pub replaced: bool,
    /// It was saved before what is on screen, which stays; `head` holds it.
    pub behind: bool,
}
/// `head` with the transcript `shown`.
fn holding(head: &Head, shown: &[SessionMessageEntry]) -> Head {
    let mut held = head.clone();
    let same_start = matches!(&head.transcript.frame, TranscriptFrame::Reset { reset }
        if reset.first().map(|row| &row.id) == shown.first().map(|row| &row.id));
    if !same_start {
        // A live transcript, which reaches back to the first message.
        held.older_message_sequence = None;
    }
    held.transcript.replay_baseline = Some(TranscriptBaseline::capture(shown));
    held.transcript.frame = TranscriptFrame::reset(shown);
    held
}
#[derive(Default)]
pub(super) struct State {
    pub head: Option<Head>,
    pub(super) provisional_read: Option<Task<()>>,
    pub(super) provisional_request: Option<String>,
    pub(super) fresh_received: bool,
    pub(super) provisional_painted: bool,
    pub older_read: Option<Task<()>>,
    live_floor: Option<u64>,
    retained_live: Option<Projection>,
}
impl State {
    pub fn stale(&self, head: &Head) -> bool {
        self.head.as_ref().is_some_and(|old| {
            head.runtime_generation < old.runtime_generation
                || (Projection::of(old) == Projection::of(head)
                    && head.cursor.version < old.cursor.version)
        })
    }
    /// Take the server's saved copy `head`, unless a newer one was read
    /// before. `shown` is the computer's transcript on screen, live or
    /// saved: this is the one place that decides which of the two is newer.
    pub fn latest(&mut self, mut head: Head, shown: &[SessionMessageEntry]) -> Option<Accepted> {
        if head.runtime_generation <= 0
            || head.cursor.epoch.is_empty()
            || head.cursor.version < 0
            || head.older_message_sequence.is_some_and(|n| n <= 0)
            || self.stale(&head)
        {
            return None;
        }
        let replaced = self
            .head
            .as_ref()
            .is_some_and(|old| Projection::of(old) != Projection::of(&head));
        let mut behind = false;
        if replaced {
            self.older_read = None;
            self.live_floor = None;
            self.retained_live = None;
        } else if let Some(old) = &self.head {
            let held = holding(old, shown);
            behind = matches!(&head.transcript.frame,
                TranscriptFrame::Reset { reset } if zuse_model::cloud::precedes_shown(reset, shown));
            if behind {
                head.transcript = held.transcript;
                head.older_message_sequence = held.older_message_sequence;
            } else if !zuse_model::cloud::merge_loaded_prefix(&held, &mut head) {
                self.retained_live = None;
            }
        }
        self.head = Some(head.clone());
        Some(Accepted {
            head,
            replaced,
            behind,
        })
    }
    pub fn start_live(&mut self, revision: u64) {
        self.live_floor = Some(revision);
    }
    pub fn observe_live(&mut self, state: &AppState) {
        if state.engine().is_some()
            && state.transcript_replayed
            && self
                .live_floor
                .is_some_and(|floor| state.transcript_revision > floor)
        {
            self.retained_live = self.head.as_ref().map(Projection::of);
        }
    }
    pub fn retains_complete_live(&self) -> bool {
        self.head
            .as_ref()
            .is_some_and(|head| self.retained_live.as_ref() == Some(&Projection::of(head)))
    }
    fn matches_page_request(&self, expected: &Head) -> bool {
        self.head.as_ref().is_some_and(|head| {
            Projection::of(head) == Projection::of(expected)
                && head.older_message_sequence == expected.older_message_sequence
        })
    }
    fn older(&mut self, expected: &Head, page: Head) -> Result<Head, ()> {
        let current = self.head.as_ref().ok_or(())?;
        let before = expected.older_message_sequence.ok_or(())?;
        if Projection::of(current) != Projection::of(expected)
            || Projection::of(&page) != Projection::of(expected)
            || current.older_message_sequence != Some(before)
            || page.cursor.version < expected.cursor.version
        {
            return Err(());
        }
        let (
            TranscriptFrame::Reset { reset: incoming },
            TranscriptFrame::Reset { reset: existing },
        ) = (&page.transcript.frame, &current.transcript.frame)
        else {
            return Err(());
        };
        let next = page.older_message_sequence.unwrap_or(0);
        if incoming.is_empty()
            || incoming.len() > 64
            || next < 0
            || next >= before
            || next.checked_add(incoming.len() as i64) != Some(before)
        {
            return Err(());
        }
        let mut ids = std::collections::HashSet::new();
        if !incoming
            .iter()
            .chain(existing.iter())
            .all(|row| ids.insert(row.id.as_str()))
        {
            return Err(());
        }
        let mut rows = incoming.to_vec();
        rows.extend(existing.iter().cloned());
        let mut head = current.clone();
        head.transcript.replay_baseline = Some(TranscriptBaseline::capture(&rows));
        head.transcript.frame = TranscriptFrame::Reset { reset: rows.into() };
        head.older_message_sequence = page.older_message_sequence;
        self.head = Some(head.clone());
        Ok(head)
    }
}
impl CloudConversation {
    /// Platform-protected saved pages can paint while a distinct fresh read is
    /// pending. They carry no authority for controls, choices or attachment.
    /// Runs as soon as the conversation opens, without waiting for the account
    /// check: the engine only decrypts a page saved for the signed-in account,
    /// and a revocation clears whatever painted.
    pub(super) fn read_provisional_history(&mut self, cx: &mut Context<Self>) {
        if self.history.provisional_read.is_some() {
            return;
        }
        // An attached computer alone is no reason to skip: until its live
        // transcript arrives the saved copy is all there is to show.
        let live = self.live_transcript_replayed(cx);
        let painted = !self.state.read(cx).transcript.is_empty();
        if self.availability.revoked() || self.history.fresh_received || live || painted {
            tracing::info!(workspace = %self.target.workspace,
                ms = self.opened_at.elapsed().as_millis() as u64,
                fresh = self.history.fresh_received, live, painted,
                "Cloud chat open: cached history skipped");
            return;
        }
        let target = self.target.clone();
        let request = uuid::Uuid::new_v4().to_string();
        self.history.provisional_request = Some(request.clone());
        let mut params = self.params();
        params["cacheOnly"] = json!(true);
        self.history.provisional_read = Some(cx.spawn(async move |this, cx| {
            let result = target
                .controller
                .client()
                .call_scoped(methods::CLOUD_HISTORY, params)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.history.provisional_request.as_deref() != Some(request.as_str()) {
                    return;
                }
                this.history.provisional_read = None;
                this.history.provisional_request = None;
                if this.availability.revoked()
                    || this.history.fresh_received
                    || this.live_transcript_replayed(cx)
                    || !this.state.read(cx).transcript.is_empty()
                    || this.target.subject != target.subject
                    || this.target.organization != target.organization
                    || this.target.workspace != target.workspace
                    || this.target.initial_session != target.initial_session
                {
                    return;
                }
                let ms = this.opened_at.elapsed().as_millis() as u64;
                let Ok(value) = result else {
                    tracing::info!(workspace = %target.workspace, ms, "Cloud chat open: cached history read failed");
                    return;
                };
                tracing::info!(workspace = %target.workspace, ms,
                    hit = value["head"].is_object(), source = "disk",
                    messages = value["head"]["transcript"]["reset"].as_array().map_or(0, Vec::len),
                    "Cloud chat open: cached history read");
                if value["provisional"] != true
                    || value["accountId"] != target.subject
                    || value["organizationId"].as_str() != target.organization.as_deref()
                {
                    return;
                }
                let Ok(head) = serde_json::from_value::<Head>(value["head"].clone()) else {
                    return;
                };
                if head.workspace_id != target.workspace
                    || head.session_id != target.initial_session
                {
                    return;
                }
                if !matches!(&head.transcript.frame, TranscriptFrame::Reset { .. }) {
                    return;
                }
                let Some(Accepted { head, .. }) = this.history.latest(head, &[]) else {
                    return;
                };
                this.history.provisional_painted = true;
                // Unlike a fresh saved head, a provisional head must not apply
                // cached queue/config/admissions or become a live watch baseline.
                this.state.update(cx, |state, cx| {
                    state.chats = head.conversations.clone();
                    if !state.chats.iter().any(|chat| chat.id == head.chat.id) {
                        state.chats.push(head.chat.clone());
                    }
                    state.selected_chat = Some(head.session_id.clone());
                    if let TranscriptFrame::Reset { reset } = &head.transcript.frame {
                        state.apply_transcript(reset.to_vec());
                    }
                    cx.notify();
                });
                cx.notify();
            });
        }));
    }
    /// An attached computer has replayed its live transcript, which outranks
    /// any saved copy.
    fn live_transcript_replayed(&self, cx: &App) -> bool {
        let state = self.state.read(cx);
        state.engine().is_some() && state.transcript_replayed
    }
    pub(super) fn load_older(&mut self, cx: &mut Context<Self>) {
        if !self.availability.owner()
            || self.state.read(cx).engine().is_some()
            || self.history.retains_complete_live()
            || self.history.older_read.is_some()
            || self.history_read.is_some()
        {
            return;
        }
        let Some(expected) = self.history.head.clone() else {
            return;
        };
        let Some(before) = expected.older_message_sequence else {
            return;
        };
        let target = self.target.clone();
        let mut params = self.params();
        params["beforeSequence"] = json!(before);
        params["cursor"] = json!(expected.cursor);
        params["incremental"] = json!(true);
        self.error = None;
        self.history.older_read = Some(cx.spawn(async move |this,cx| {
            let result = target.controller.client().call_scoped(methods::CLOUD_HISTORY, params).await;
            let _ = this.update(cx,|this,cx| {
                if !this.availability.owner()
                    || this.target.subject != target.subject
                    || this.target.organization != target.organization
                    || this.target.workspace != target.workspace
                    || this.target.initial_session != target.initial_session { return; }
                // Access denial belongs to this task's authority, even when a
                // newer projection or live attachment superseded this page.
                if let Some(error) = result.as_ref().err().filter(|error| access_revoked(error)) {
                    this.revoke_for_history_error(error, cx);
                    return;
                }
                if !this.history.matches_page_request(&expected) { return; }
                this.history.older_read = None;
                if this.state.read(cx).engine().is_some() || this.history.retains_complete_live() { return; }
                match result {
                    Ok(value) if value["accountId"] == target.subject
                        && value["organizationId"].as_str() == target.organization.as_deref() => {
                        let accepted = serde_json::from_value::<Head>(value["head"].clone()).ok()
                            .and_then(|page| this.history.older(&expected,page).ok());
                        if let Some(head) = accepted { this.project_saved_history(&head, false, cx); }
                        else { this.error = Some("Earlier history changed. Refresh this conversation before trying again.".into()); }
                    }
                    Ok(_) => this.revoke(cx),
                    Err(_) => this.error = Some("Earlier history could not be loaded. Try again when connected.".into()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    /// Show saved history. One `behind` what is on screen changes nothing
    /// there but the messages the server's records add.
    pub(super) fn project_saved_history(
        &mut self,
        head: &Head,
        behind: bool,
        cx: &mut Context<Self>,
    ) {
        // Only a flowing live transcript outranks saved history. An attached
        // connection that is reconnecting (after a sleep, a lost network)
        // delivers nothing, and holding saved history back left finished
        // steps showing as running for as long as it stayed down. When it
        // returns, its opening frame replaces these rows again.
        if self.live_connected(cx) {
            return;
        }
        // What waits in the chat is the server's records' to say, never the
        // saved history's.
        let records = self.composer.read(cx).cloud_records().to_vec();
        self.state.update(cx, |state, cx| {
            if !behind {
                state.chats = head.conversations.clone();
                if !state.chats.iter().any(|chat| chat.id == head.chat.id) {
                    state.chats.push(head.chat.clone());
                }
                state.selected_chat = Some(head.session_id.clone());
                let _ = state.receive_transcript_update(head.transcript.clone(), cx);
            }
            // A message the server took that the transcript lacks still
            // shows, from its record.
            let rows = crate::cloud_history::CloudHistory::record_rows(
                head,
                &records,
                crate::cloud_history::computer_rows(&state.transcript),
            );
            if rows != state.transcript {
                state.apply_transcript(rows);
            }
            cx.notify();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn head(ids: &[&str], before: Option<i64>) -> Head {
        serde_json::from_value(json!({"schemaVersion":1,"payloadFormat":"fixture","workspaceId":"task","sessionId":"session","runtimeGeneration":1,"cursor":{"epoch":"epoch","version":2},"chat":{"id":"session","deviceId":"cloud:task","archived":false,"createdAt":"2026-10-31T00:00:00Z"},"conversations":[],"transcript":{"reset":ids.iter().map(|id|json!({"id":id,"role":"assistant","parts":[{"id":id,"kind":"text","text":id}],"createdAt":1,"deviceId":"cloud:task"})).collect::<Vec<_>>()},"queue":[],"queuePaused":false,"olderMessageSequence":before})).unwrap()
    }
    /// The server's record of message `id`, accepted at `at`.
    fn record(
        id: &str,
        text: &str,
        state: zuse_protocol::messages::MessageState,
        at: i64,
    ) -> zuse_protocol::messages::MessageRecord {
        serde_json::from_value(json!({
            "messageId": id, "sessionId": "session", "state": state, "attempt": 1,
            "revision": 1, "acceptedAt": at, "input": {"text": text},
        }))
        .unwrap()
    }
    use zuse_protocol::messages::MessageState::{
        Accepted, Cancelled, Finished, Held, Interrupted, Started,
    };
    /// The owner's "yoo" chat: the record names the first message by one id,
    /// the computer's transcript records it under another and replies.
    /// Exactly one user bubble shows, never a second one appended after the
    /// reply.
    #[test]
    fn first_message_recorded_under_the_computers_id_shows_once() {
        let entry = |id: &str, role, text: &str| zuse_model::SessionMessageEntry {
            id: id.into(),
            role,
            parts: vec![zuse_model::MessagePart::Text {
                id: format!("text:{id}"),
                text: text.into(),
            }],
            created_at: 1,
            device_id: "cloud:task".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        };
        let transcript = vec![
            entry("runtime-user", zuse_model::MessageRole::User, "yoo"),
            entry(
                "runtime-reply",
                zuse_model::MessageRole::Assistant,
                "Yoo! What are we working on?",
            ),
        ];
        let records = vec![record("admitted-first", "yoo", Finished, 0)];
        let rows = crate::cloud_history::CloudHistory::record_rows(
            &head(&[], None),
            &records,
            transcript.clone(),
        );
        assert_eq!(rows.len(), 2, "one user bubble and the reply");
        // A newer message with the same text that the transcript has not
        // reached yet still shows.
        let mut more = records.clone();
        more.push(record("second", "yoo", Accepted, 2));
        let rows = crate::cloud_history::CloudHistory::record_rows(
            &head(&[], None),
            &more,
            transcript.clone(),
        );
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[2].id, "second");
        // Held for its computer it is still about to run: its bubble stays,
        // whatever position the server gives it.
        more[1].state = Held;
        more[1].position = Some(1);
        let rows = crate::cloud_history::CloudHistory::record_rows(
            &head(&[], None),
            &more,
            transcript.clone(),
        );
        assert_eq!(rows.len(), 3);
        // One the server placed in the queue is listed there, never as a
        // bubble.
        more[1].intent = zuse_protocol::messages::Intent::Queue;
        let rows =
            crate::cloud_history::CloudHistory::record_rows(&head(&[], None), &more, transcript);
        assert_eq!(rows.len(), 2);
    }
    /// The chat as the owner's long cloud chat had it: entries alternate
    /// the user's message and the agent's reply, one second apart.
    fn chat(range: std::ops::Range<i64>, before: Option<i64>) -> Head {
        let mut head = head(&[], before);
        let rows: Vec<zuse_model::SessionMessageEntry> = range
            .map(|n| {
                let (role, text) = if n % 2 == 1 {
                    (zuse_model::MessageRole::User, format!("message {n}"))
                } else {
                    (zuse_model::MessageRole::Assistant, format!("reply {n}"))
                };
                zuse_model::SessionMessageEntry {
                    id: format!("entry-{n}"),
                    role,
                    parts: vec![zuse_model::MessagePart::Text {
                        id: format!("text-{n}"),
                        text,
                    }],
                    created_at: n * 1_000_000,
                    device_id: "cloud:task".into(),
                    status: None,
                    continuation_of: None,
                    duration_ms: None,
                }
            })
            .collect();
        head.transcript.frame = TranscriptFrame::Reset { reset: rows.into() };
        head
    }
    fn rows(head: &Head) -> Vec<zuse_model::SessionMessageEntry> {
        let TranscriptFrame::Reset { reset } = &head.transcript.frame else {
            panic!("reset")
        };
        reset.to_vec()
    }
    /// The server's record of each user message in `chat`, finished. The
    /// computer records the first one under its own id.
    fn sent(range: std::ops::Range<i64>) -> Vec<zuse_protocol::messages::MessageRecord> {
        range
            .filter(|n| n % 2 == 1)
            .map(|n| {
                let id = if n == 1 {
                    "launch".to_owned()
                } else {
                    format!("entry-{n}")
                };
                let state = if n == 7 { Cancelled } else { Finished };
                record(&id, &format!("message {n}"), state, n * 1_000_000 - 500)
            })
            .collect()
    }
    fn ids(rows: &[zuse_model::SessionMessageEntry]) -> Vec<&str> {
        rows.iter().map(|row| row.id.as_str()).collect()
    }
    /// The first page holds entries 17–48; the user's finished messages
    /// from entries 1–16 are on the unloaded page and never show after the
    /// latest turn without their replies.
    #[test]
    fn finished_messages_before_the_loaded_page_add_no_bubbles() {
        let page = chat(17..49, Some(16));
        let mut records = sent(1..49);
        // Even one from that page nobody looked at yet stays with it.
        records[2].state = Interrupted;
        records[2].notice_open = true;
        let shown = crate::cloud_history::CloudHistory::record_rows(&page, &records, rows(&page));
        assert_eq!(
            ids(&shown),
            ids(&rows(&page)),
            "only the page's own entries"
        );
    }
    /// Loading entries 1–16 shows each message exactly once, including the
    /// first one the computer recorded under its own id.
    #[test]
    fn loading_the_earlier_page_shows_each_message_once() {
        let mut state = State::default();
        let first = chat(17..49, Some(16));
        state.latest(first.clone(), &[]).unwrap();
        let merged = state.older(&first, chat(1..17, None)).unwrap();
        let records = sent(1..49);
        let shown =
            crate::cloud_history::CloudHistory::record_rows(&merged, &records, rows(&merged));
        let expected: Vec<String> = (1..49).map(|n| format!("entry-{n}")).collect();
        assert_eq!(
            ids(&shown),
            expected.iter().map(String::as_str).collect::<Vec<_>>()
        );
    }
    /// A message the computer hasn't recorded yet still shows, after the
    /// latest turn and oldest first, even when the same text was sent before.
    #[test]
    fn pending_messages_still_show_at_the_end_in_order() {
        let page = chat(17..49, Some(16));
        let mut records = sent(1..49);
        records.push(record("sent-later", "and this", Accepted, 60_000_000));
        records.push(record("running-now", "message 47", Started, 50_000_000));
        // One that ended badly and nobody looked at yet may have run: it
        // shows. One that is dealt with does not.
        let mut lost = record("lost", "is it up?", Interrupted, 70_000_000);
        lost.notice_open = true;
        lost.started_at = Some(70_000_000);
        // One that never ran stands where it was sent, not here
        // (`AppState::unrun`), and nobody is asked about a report.
        let mut unrun = lost.clone();
        unrun.message_id = "unrun".into();
        unrun.started_at = None;
        let mut report = lost.clone();
        report.message_id = "report".into();
        report.origin = Some("report".into());
        records.extend([lost, unrun, report]);
        records.push(record("dismissed", "never mind", Interrupted, 80_000_000));
        let shown = crate::cloud_history::CloudHistory::record_rows(&page, &records, rows(&page));
        let loaded = rows(&page);
        let mut expected = ids(&loaded);
        expected.extend(["running-now", "sent-later", "lost"]);
        assert_eq!(ids(&shown), expected);
    }
    /// A saved conversation that can only be read shows what never ran where
    /// it was sent and why, with nothing to click, and no report of a thread.
    #[test]
    fn a_read_only_conversation_shows_what_never_ran() {
        let page = chat(17..49, Some(16));
        let mut state = crate::state::AppState::new();
        state.selected_chat = Some("session".into());
        state.apply_transcript(rows(&page));
        let mut unrun = record("unrun", "is it up?", Interrupted, 30_000_000);
        unrun.can_retry = true;
        let mut report = unrun.clone();
        report.message_id = "report".into();
        report.origin = Some("report".into());
        crate::composer::cloud::show_unrun(&mut state, "session", &[unrun, report]);
        let shown: Vec<_> = state.unrun(true).iter().map(|it| it.id.clone()).collect();
        assert_eq!(shown, ["unrun"]);
        assert_eq!(state.message_notes.len(), 1);
        let note = state.message_notes["unrun"].failed.clone().unwrap();
        assert!(note.said.contains("Reference: "), "{}", note.said);
        assert!(!note.can_retry && !note.open);
    }
    #[test]
    fn older_page_requires_same_projection_cursor_and_contiguous_unique_range() {
        let current = head(&["tail"], Some(2));
        let page = head(&["one", "two"], None);
        for mutation in [
            "workspace",
            "session",
            "generation",
            "epoch",
            "version",
            "cursor",
            "gap",
            "duplicate",
            "overlap",
        ] {
            let mut state = State::default();
            state.latest(current.clone(), &[]).unwrap();
            let mut bad = page.clone();
            let mut expected = current.clone();
            match mutation {
                "workspace" => bad.workspace_id = "other".into(),
                "session" => bad.session_id = "other".into(),
                "generation" => bad.runtime_generation += 1,
                "epoch" => bad.cursor.epoch = "other".into(),
                "version" => bad.cursor.version = 1,
                "cursor" => expected.older_message_sequence = Some(3),
                "gap" => bad = head(&["one"], None),
                "duplicate" => bad = head(&["one", "one"], None),
                "overlap" => bad = head(&["one", "tail"], None),
                _ => unreachable!(),
            }
            if mutation == "cursor" {
                assert!(!state.matches_page_request(&expected));
            }
            assert!(state.older(&expected, bad).is_err(), "{mutation}");
            assert_eq!(state.head.unwrap().older_message_sequence, Some(2));
        }
        let mut state = State::default();
        state.latest(current.clone(), &[]).unwrap();
        let merged = state.older(&current, page).unwrap();
        assert!(merged.older_message_sequence.is_none());
        let TranscriptFrame::Reset { reset } = merged.transcript.frame else {
            panic!("reset")
        };
        assert_eq!(
            reset.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
            vec!["one", "two", "tail"]
        );
    }
    #[test]
    fn latest_projection_changes_clear_old_ranges_and_reject_generation_or_version_rollback() {
        let mut state = State::default();
        let mut current = head(&["tail"], Some(2));
        current.runtime_generation = 2;
        state.latest(current.clone(), &[]).unwrap();
        let mut stale = current.clone();
        stale.runtime_generation = 1;
        assert!(state.latest(stale, &[]).is_none());
        let mut stale = current.clone();
        stale.cursor.version = 1;
        assert!(state.latest(stale, &[]).is_none());
        state.retained_live = Some(Projection::of(&current));
        let mut reset = current;
        reset.cursor.epoch = "new-epoch".into();
        reset.cursor.version = 0;
        assert!(state.latest(reset, &[]).unwrap().replaced);
        assert!(!state.retains_complete_live());
    }
}
