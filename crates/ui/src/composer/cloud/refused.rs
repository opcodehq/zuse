//! A message its computer refused before it ran (its files were too large
//! together, too many, missing; the agent, model or access mode no longer
//! fits). It never sits in the chat as a dimmed bubble: its text and files
//! go straight back into the draft (merged with what was already typed),
//! the chat keeps a faint note, and a tray on the composer says why.
//!
//! ```text
//! sent ─▶ admitted ─▶ computer refuses ─▶ bubble leaves; text + files back in the draft
//!                                          tray: ⚠ why · Discard · Split into N (size only)
//!                                            ├─ remove files until it fits ─▶ tray goes ─▶ Send
//!                                            ├─ Split ─▶ batches that fit, the text with the first
//!                                            └─ Discard ─▶ what came back leaves the draft
//! ```
//!
//! Its files come from the copy kept for re-upload (see `reupload`); after a
//! restart only its text comes back.
use super::runtime_update::{Held, message_id};
use super::*;

/// How many refused messages keep their files until their refusal arrives.
const KEPT: usize = 4;

/// A refused message, back in the draft.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::composer) struct Restored {
    code: String,
    /// The text that came back, as put in the draft (empty when none did).
    text: String,
    /// Ids of the files that came back.
    files: Vec<String>,
    /// Staged context restored with this message, removed with it on discard.
    contexts: Vec<String>,
    /// What the refusing computer takes, for refusals about the files.
    limit: Option<AttachmentLimit>,
}

#[derive(Default)]
pub(in crate::composer) struct State {
    restored: Option<Restored>,
    /// Files of sent messages that were refused, newest last (bounded).
    files: std::collections::VecDeque<Held>,
    /// Refusals already put back (or too old to).
    settled: HashSet<String>,
}

/// What the tray on the composer says about a refused message.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RefusedTray {
    /// A few words: "Too large together · 34 MB of 20 MB — remove 4 to send".
    pub(crate) reason: String,
    /// The whole explanation, in the tooltip.
    pub(crate) detail: String,
    /// How many messages Split would send; `None` hides it.
    pub(crate) split: Option<usize>,
}

/// The refusal's few words.
fn short_reason(code: &str) -> &'static str {
    match code {
        "cloud_command_assets_too_large" | "cloud_task_assets_too_large" => "Too large together",
        "cloud_command_assets_too_many" => "Too many files",
        "cloud_command_upload_missing" | "cloud_command_upload_outside_uploads" => {
            "Files missing on the computer"
        }
        "cloud_command_agent_changed"
        | "cloud_command_model_changed"
        | "cloud_command_agent_not_installed"
        | "cloud_command_agent_catalog_invalid" => "Agent or model unavailable",
        "cloud_command_permission_policy_changed" | "cloud_command_permission_policy_missing" => {
            "Access mode unavailable"
        }
        _ => "Didn't run",
    }
}

/// What the refusing computer takes, for refusals about the files.
fn refusal_limit(code: &str) -> Option<AttachmentLimit> {
    use zuse_protocol::cloud_assets as assets;
    match code {
        // A computer that refuses these runs a runtime that takes 8 files,
        // 20 MB together (newer ones are held for an update by the server).
        "cloud_command_assets_too_large" | "cloud_command_assets_too_many" => {
            Some(AttachmentLimit {
                files: assets::LEGACY_MAX_ASSETS,
                bytes: assets::LEGACY_MAX_MESSAGE_BYTES,
            })
        }
        "cloud_task_assets_too_large" => Some(AttachmentLimit::new(assets::MAX_ASSETS)),
        _ => None,
    }
}

fn mb(bytes: usize) -> usize {
    bytes.div_ceil(1024 * 1024)
}

fn total(files: &[StagedAttachment]) -> usize {
    files.iter().map(|file| file.bytes().len()).sum()
}

/// The files that push a draft past `limit`: in order, the first that fit
/// stay and every one after that doesn't is over.
fn over<'a>(limit: AttachmentLimit, files: &'a [StagedAttachment]) -> Vec<&'a str> {
    let (mut count, mut bytes) = (0usize, 0usize);
    files
        .iter()
        .filter(|file| {
            let size = file.bytes().len();
            if count < limit.files && bytes.saturating_add(size) <= limit.bytes {
                count += 1;
                bytes += size;
                false
            } else {
                true
            }
        })
        .map(|file| file.id.as_str())
        .collect()
}

/// The files in order, in batches that each fit `limit`.
fn batches(limit: AttachmentLimit, files: Vec<StagedAttachment>) -> Vec<Vec<StagedAttachment>> {
    let mut out: Vec<Vec<StagedAttachment>> = Vec::new();
    let mut bytes = 0usize;
    for file in files {
        let size = file.bytes().len();
        let full = out
            .last()
            .is_none_or(|batch| batch.len() >= limit.files || bytes + size > limit.bytes);
        if full {
            out.push(Vec::new());
            bytes = 0;
        }
        bytes += size;
        out.last_mut().expect("a batch").push(file);
    }
    out
}

impl Composer {
    /// The newest message its computer refused for a known reason goes back
    /// into the draft, once. Older refusals, and one with anything sent
    /// after it, are settled without coming back.
    pub(super) fn observe_cloud_refused(&mut self, admissions: &Value, cx: &mut Context<Self>) {
        let Some(rows) = admissions.as_array() else {
            return;
        };
        let settled = &self.cloud.refused.settled;
        let refused: Vec<&Value> = rows
            .iter()
            .filter(|row| {
                row["executionState"] == "failed"
                    && row["messageId"].as_str().is_some_and(|id| !id.is_empty())
                    && row["commandId"]
                        .as_str()
                        .is_some_and(|id| !id.is_empty() && !settled.contains(id))
                    && row["errorCode"].as_str().is_some_and(|code| {
                        zuse_engine::cloud::task_commands::refusal_message(code).is_some()
                    })
            })
            .collect();
        let Some(newest) = refused
            .iter()
            .max_by_key(|row| row["createdAt"].as_i64().unwrap_or_default())
            .copied()
        else {
            return;
        };
        for row in &refused {
            if let Some(id) = row["commandId"].as_str() {
                self.cloud.refused.settled.insert(id.to_owned());
            }
        }
        let at = newest["createdAt"].as_i64().unwrap_or_default();
        let later = rows.iter().any(|row| {
            row["commandId"] != newest["commandId"]
                && row["createdAt"].as_i64().unwrap_or_default() > at
        });
        if !later {
            let newest = newest.clone();
            self.restore_cloud_refused(&newest, cx);
        }
    }
    /// Keep a sent message's files in case its computer refuses it.
    pub(super) fn keep_refused_files(&mut self, held: Held) {
        let files = &mut self.cloud.refused.files;
        let id = message_id(&held.request).map(str::to_owned);
        files.retain(|kept| message_id(&kept.request).map(str::to_owned) != id);
        files.push_back(held);
        while files.len() > KEPT {
            files.pop_front();
        }
    }
    /// The refused message leaves the chat; its text (merged ahead of what
    /// was already typed) and files go back into the draft.
    fn restore_cloud_refused(&mut self, row: &Value, cx: &mut Context<Self>) {
        let message = row["messageId"].as_str().unwrap_or_default().to_owned();
        let code = row["errorCode"].as_str().unwrap_or_default().to_owned();
        if let Some(task) = &self.cloud.native {
            let session = task.target.initial_session.clone();
            self.state.update(cx, |state, cx| {
                state.remove_admission_message(&session, &message);
                cx.notify();
            });
        }
        let files = &mut self.cloud.refused.files;
        let held = files
            .iter()
            .position(|held| message_id(&held.request) == Some(message.as_str()))
            .and_then(|ix| files.remove(ix));
        let mut take = held.map(|held| held.take).unwrap_or_default();
        if take.text().is_empty() && take.contexts.is_empty() {
            let text = row["text"].as_str().unwrap_or_default();
            let text = zuse_protocol::message_attachments::parse(text).text;
            take = DraftTake::from_prompt(&text, take.files().to_vec(), &message);
        }
        let text = take.text().to_owned();
        let current = self.input.read(cx).text().to_string();
        // Already there (a draft kept across a restart): not twice.
        let text = if text.trim().is_empty() || current.contains(text.trim()) {
            String::new()
        } else {
            text
        };
        if !text.is_empty() {
            let merged = if current.trim().is_empty() {
                text.clone()
            } else {
                format!("{text}\n\n{current}")
            };
            self.input
                .update(cx, |input, cx| input.set_text(merged, cx));
        }
        let files = take
            .files()
            .iter()
            .map(|file| file.id.clone())
            .filter(|id| !self.staged().iter().any(|file| file.id == *id))
            .collect();
        let contexts = take
            .contexts
            .iter()
            .map(|context| context.id.clone())
            .collect();
        // Its text is placed above; its files and context come back here.
        let key = self.current_key.clone();
        self.hand_back_draft(take, &key, &[], cx);
        self.cloud.refused.restored = Some(Restored {
            limit: refusal_limit(&code),
            code,
            text,
            files,
            contexts,
        });
        // The status line said the same; the tray says it now.
        self.failure = None;
        cx.emit(ComposerEvent::CloudLaunchChanged);
        cx.notify();
    }
    fn draft_has_content(&self, cx: &App) -> bool {
        !self.input.read(cx).text().trim().is_empty()
            || !self.staged().is_empty()
            || self.staged_note_count(cx) > 0
    }
    fn refused_limit(&self) -> Option<AttachmentLimit> {
        self.cloud.refused.restored.as_ref()?.limit
    }
    /// Whether the chat says "Your last message didn't send": while what
    /// came back is still in the draft, unsent.
    pub(crate) fn cloud_refused_note(&self, cx: &App) -> bool {
        self.cloud.refused.restored.is_some() && self.draft_has_content(cx)
    }
    /// The draft's files that push it past what the refusing computer takes.
    pub(crate) fn cloud_refused_over(&self) -> HashSet<String> {
        self.refused_limit()
            .map(|limit| {
                over(limit, self.staged())
                    .into_iter()
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }
    /// The tray on the composer: why the message came back, until the draft
    /// fits again (or, for other reasons, until it is sent or discarded).
    pub(crate) fn cloud_refused_tray(&self, cx: &App) -> Option<RefusedTray> {
        let restored = self.cloud.refused.restored.as_ref()?;
        if !self.draft_has_content(cx) {
            return None;
        }
        let detail = zuse_engine::cloud::task_commands::refusal_message(&restored.code)
            .unwrap_or("The computer couldn't take this message.")
            .to_owned();
        let Some(limit) = restored.limit else {
            return Some(RefusedTray {
                reason: short_reason(&restored.code).to_owned(),
                detail,
                split: None,
            });
        };
        let staged = self.staged();
        let over = over(limit, staged).len();
        if over == 0 {
            return None;
        }
        let bytes = total(staged);
        let too_large = bytes > limit.bytes;
        let reason = if too_large {
            format!(
                "Too large together · {} MB of {} MB",
                mb(bytes),
                mb(limit.bytes)
            )
        } else {
            format!("Too many files · {} of {}", staged.len(), limit.files)
        };
        let detail = if too_large {
            format!(
                "{} files add up to {} MB; this computer takes up to {} MB in one message. Remove some, or split them into messages that fit.",
                staged.len(),
                mb(bytes),
                mb(limit.bytes)
            )
        } else {
            format!(
                "This computer takes up to {} files in one message. Remove some and send again.",
                limit.files
            )
        };
        // Split only helps when the files are too large together.
        let split = too_large
            .then(|| batches(limit, staged.to_vec()))
            .filter(|batches| {
                batches.len() > 1
                    && batches
                        .iter()
                        .all(|batch| limit.fit(&[], batch.clone()).1 == 0)
            })
            .map(|batches| batches.len());
        Some(RefusedTray {
            reason: format!("{reason} — remove {over} to send"),
            detail,
            split,
        })
    }
    /// Send waits while the draft holds more than the refusing computer
    /// takes; the tray says what to remove.
    pub(super) fn cloud_refused_blocks_send(&self) -> bool {
        self.refused_limit()
            .is_some_and(|limit| !over(limit, self.staged()).is_empty())
    }
    /// The draft was sent: what came back has gone out.
    pub(super) fn settle_cloud_refused(&mut self) {
        self.cloud.refused.restored = None;
    }
    /// Clicking the chat's note: the draft it points to takes focus.
    pub(crate) fn focus_cloud_draft(&mut self, cx: &mut Context<Self>) {
        self.focus_pending = true;
        cx.notify();
    }
    /// Discard: what came back leaves the draft; anything typed before it
    /// stays.
    pub(crate) fn discard_cloud_refused(&mut self, cx: &mut Context<Self>) {
        let Some(restored) = self.cloud.refused.restored.take() else {
            return;
        };
        if !restored.text.is_empty() {
            let current = self.input.read(cx).text().to_string();
            if current.contains(&restored.text) {
                let rest = current.replacen(&restored.text, "", 1).trim().to_owned();
                self.input.update(cx, |input, cx| input.set_text(rest, cx));
            }
        }
        self.drafts
            .retain_files(&self.current_key, |file| !restored.files.contains(&file.id));
        let key = self.current_key.clone();
        self.state.update(cx, |state, cx| {
            for id in restored.contexts {
                state.remove_context_item(&key, &id);
            }
            cx.notify();
        });
        self.sync_attachment_chips(cx);
        cx.notify();
    }
    /// Split: the files go in batches that each fit what the computer
    /// takes, the text with the first. A batch that can't go stops the rest,
    /// which stay in the draft.
    pub(crate) fn split_cloud_refused(&mut self, cx: &mut Context<Self>) {
        let Some(limit) = self.refused_limit() else {
            return;
        };
        let batches = batches(limit, self.staged().to_vec());
        if batches.len() < 2 {
            return;
        }
        let text = self.input.read(cx).text().to_string();
        let busy = self.button_mode(cx) != SendButtonMode::Send;
        self.settle_cloud_refused();
        let key = self.current_key.clone();
        let mut batches = std::collections::VecDeque::from(batches);
        let mut first = true;
        while let Some(batch) = batches.pop_front() {
            self.drafts.replace_files(&key, batch);
            let text = if first { text.clone() } else { String::new() };
            self.input
                .update(cx, |input, cx| input.set_text(text.clone(), cx));
            // Later batches wait their turn behind the first.
            self.send_cloud_task(text, busy || !first, cx);
            first = false;
            if !self.staged().is_empty() {
                let mut files = self.staged().to_vec();
                files.extend(batches.drain(..).flatten());
                self.drafts.replace_files(&key, files);
                break;
            }
        }
        self.sync_attachment_chips(cx);
        cx.notify();
    }
}

#[cfg(feature = "appshots-fixture")]
impl Composer {
    /// Show a refused message back in the draft, as a cloud chat does: its
    /// text and files, the tray, and the files over the limit outlined.
    pub fn fixture_cloud_refused(
        &mut self,
        code: &str,
        text: &str,
        files: Vec<StagedAttachment>,
        cx: &mut Context<Self>,
    ) {
        self.input
            .update(cx, |input, cx| input.set_text(text.to_owned(), cx));
        let ids = files.iter().map(|file| file.id.clone()).collect();
        self.drafts.replace_files(&self.current_key, files);
        self.sync_attachment_chips(cx);
        self.cloud.refused.restored = Some(Restored {
            code: code.to_owned(),
            text: text.to_owned(),
            files: ids,
            contexts: Vec::new(),
            limit: refusal_limit(code),
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(name: &str) -> StagedAttachment {
        crate::attachments::stage_png_bytes(name.to_owned(), vec![7; 4_400_000])
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    fn composer(cx: &mut gpui::TestAppContext) -> (Entity<AppState>, Entity<Composer>) {
        let (composer, state, _requests, _replies) =
            super::super::runtime_update::tests::composer_with_requests(cx);
        (state, composer)
    }

    fn echoes(state: &Entity<AppState>, cx: &mut gpui::TestAppContext) -> usize {
        state.read_with(cx, |s, _| s.pending_echoes().len())
    }

    const TEXT: &str = "you see how good these onboarding is?";

    fn sent(c: &mut Composer, cx: &mut Context<Composer>) {
        let request = json!({"commandId":"cmd-1","action":{"type":"submit","messageId":"msg-1"}});
        c.keep_cloud_files(
            &request,
            DraftTake::detached(
                TEXT.into(),
                (0..8).map(|i| png(&format!("shot-{i}.png"))).collect(),
            ),
        );
        c.push_cloud_echo("session", "msg-1", TEXT, cx);
    }

    fn refused_rows(code: &str) -> Value {
        json!([{"commandId":"cmd-1","messageId":"msg-1","executionState":"failed",
            "errorCode":code,"createdAt":5,"text":TEXT}])
    }

    fn text(c: &Composer, cx: &App) -> String {
        c.input.read(cx).text().to_string()
    }

    #[gpui::test]
    fn a_refused_message_comes_back_to_the_draft_with_why(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (state, composer) = composer(cx);
        composer.update(cx, |c, cx| {
            sent(c, cx);
            c.apply_cloud_admissions(&refused_rows("cloud_command_assets_too_large"), cx);
        });
        assert_eq!(echoes(&state, cx), 0, "no dimmed bubble stays in the chat");
        composer.update(cx, |c, cx| {
            assert_eq!(text(c, cx), TEXT);
            assert_eq!(c.staged().len(), 8, "every file comes back");
            assert!(c.cloud_refused_note(cx), "the chat says where it went");
            let tray = c.cloud_refused_tray(cx).expect("the tray says why");
            // Eight unshrunk screenshots, about 34 MB, on a 20 MB runtime:
            // four fit, the other four are over.
            assert_eq!(
                tray.reason,
                "Too large together · 34 MB of 20 MB — remove 4 to send"
            );
            assert!(tray.detail.contains("34 MB"));
            assert_eq!(tray.split, Some(2));
            assert_eq!(c.cloud_refused_over().len(), 4);
            assert!(c.cloud_refused_blocks_send());
            // A later read of the same rows doesn't bring it back twice.
            c.apply_cloud_admissions(&refused_rows("cloud_command_assets_too_large"), cx);
            assert_eq!(text(c, cx), TEXT);
            assert_eq!(c.staged().len(), 8);
            // Removing the four over the limit: the tray goes, Send goes.
            let keep: Vec<_> = c.staged()[..4].to_vec();
            let key = c.current_key.clone();
            c.drafts.replace_files(&key, keep);
            assert!(c.cloud_refused_tray(cx).is_none(), "fits again");
            assert!(c.cloud_refused_over().is_empty());
            assert!(!c.cloud_refused_blocks_send());
        });
    }

    #[gpui::test]
    fn a_refused_message_merges_with_what_was_typed(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (_state, composer) = composer(cx);
        composer.update(cx, |c, cx| {
            sent(c, cx);
            c.input
                .update(cx, |input, cx| input.set_text("and the settings page", cx));
            c.apply_cloud_admissions(&refused_rows("cloud_command_assets_too_large"), cx);
            assert_eq!(text(c, cx), format!("{TEXT}\n\nand the settings page"));
            // Discard: what came back leaves; what was typed stays.
            c.discard_cloud_refused(cx);
            assert_eq!(text(c, cx), "and the settings page");
            assert!(c.staged().is_empty());
            assert!(c.cloud_refused_tray(cx).is_none());
            assert!(!c.cloud_refused_note(cx));
        });
    }

    /// A refused message's annotation comes back as a chip, once, whether
    /// this app still holds the message or only the server's row does.
    #[gpui::test]
    fn a_refused_message_brings_its_annotation_back(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        for held in [true, false] {
            let (_state, composer) = composer(cx);
            composer.update(cx, |c, cx| {
                let note = crate::context_items::chat_annotation("session", "Quoted", "Fix it");
                let newer = crate::context_items::chat_annotation("session", "Other", "Later");
                let prompt = crate::context_items::with_contexts(TEXT, &[note.clone()]);
                if held {
                    let mut take = DraftTake::detached(TEXT.into(), files(2, 1024));
                    take.contexts.push(note.clone());
                    let request =
                        json!({"commandId":"cmd-1","action":{"type":"submit","messageId":"msg-1"}});
                    c.keep_cloud_files(&request, take);
                }
                c.push_cloud_echo("session", "msg-1", &prompt, cx);
                c.stage_context(newer.clone(), cx);
                let mut rows = refused_rows("cloud_command_model_changed");
                rows[0]["text"] = json!(prompt);
                for _ in 0..2 {
                    c.apply_cloud_admissions(&rows, cx);
                }
                assert_eq!(text(c, cx), TEXT);
                let staged = c.staged_contexts(cx);
                let bodies: Vec<_> = staged.iter().map(|context| &context.body).collect();
                assert_eq!(bodies, [&newer.body, &note.body]);
                c.discard_cloud_refused(cx);
                assert_eq!(text(c, cx), "");
                assert_eq!(c.staged_contexts(cx), [newer]);
            });
        }
    }

    #[gpui::test]
    fn other_refusals_say_why_with_discard_only(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (_state, composer) = composer(cx);
        composer.update(cx, |c, cx| {
            sent(c, cx);
            c.apply_cloud_admissions(&refused_rows("cloud_command_model_changed"), cx);
            let tray = c.cloud_refused_tray(cx).expect("the tray says why");
            assert_eq!(tray.reason, "Agent or model unavailable");
            assert_eq!(tray.split, None, "splitting doesn't help here");
            assert!(c.cloud_refused_over().is_empty());
            assert!(!c.cloud_refused_blocks_send());
            assert_eq!(c.staged().len(), 8);
        });
    }

    #[gpui::test]
    fn too_many_files_has_no_split(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (_state, composer) = composer(cx);
        composer.update(cx, |c, cx| {
            let request =
                json!({"commandId":"cmd-1","action":{"type":"submit","messageId":"msg-1"}});
            c.keep_cloud_files(&request, DraftTake::detached(TEXT.into(), files(12, 1024)));
            c.push_cloud_echo("session", "msg-1", TEXT, cx);
            c.apply_cloud_admissions(&refused_rows("cloud_command_assets_too_many"), cx);
            let tray = c.cloud_refused_tray(cx).unwrap();
            assert_eq!(tray.reason, "Too many files · 12 of 8 — remove 4 to send");
            assert_eq!(tray.split, None);
        });
    }

    #[gpui::test]
    fn split_sends_batches_that_fit_with_the_text_first(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (_state, composer) = composer(cx);
        composer.update(cx, |c, cx| {
            let target = c.native_cloud_target().cloned().unwrap();
            let mut config = json!({"agent":"codex","model":"gpt-6.1-sol",
                "runtimeMode":"full-access","queueRunSelectionVersion":1});
            config[zuse_protocol::cloud_assets::MESSAGE_LIMIT_FIELD] = json!(20);
            c.set_cloud_task(target, config, cx);
            sent(c, cx);
            c.apply_cloud_admissions(&refused_rows("cloud_command_assets_too_large"), cx);
            c.split_cloud_refused(cx);
            assert!(c.staged().is_empty(), "every file went");
            assert_eq!(text(c, cx), "");
            assert!(c.cloud_refused_tray(cx).is_none());
            assert!(!c.cloud_refused_note(cx));
            let first = c
                .cloud
                .pending_native
                .clone()
                .expect("the first batch goes");
            assert_eq!(first["action"]["payload"]["request"]["prompt"], TEXT);
            assert_eq!(c.cloud.native_take.as_ref().unwrap().files().len(), 4);
            let later: Vec<_> = c.cloud.outbox.later.iter().collect();
            assert_eq!(later.len(), 1, "the rest waits behind it");
            assert_eq!(later[0].take.files().len(), 4);
            assert_eq!(later[0].take.text(), "");
            assert!(
                total(later[0].take.files())
                    <= zuse_protocol::cloud_assets::LEGACY_MAX_MESSAGE_BYTES
            );
        });
    }

    fn files(n: usize, size: usize) -> Vec<StagedAttachment> {
        (0..n)
            .map(|i| crate::attachments::stage_png_bytes(format!("shot-{i}.png"), vec![1; size]))
            .collect()
    }

    fn with_limit(c: &mut Composer, limit: Option<usize>, cx: &mut Context<Composer>) {
        let target = c.native_cloud_target().cloned().unwrap();
        let mut config = json!({"agent":"codex","model":"gpt-6.1-sol","runtimeMode":"full-access"});
        if let Some(limit) = limit {
            config[zuse_protocol::cloud_assets::MESSAGE_LIMIT_FIELD] = json!(limit);
        }
        c.set_cloud_task(target, config, cx);
    }

    #[gpui::test]
    fn a_cloud_draft_takes_twenty_files_and_refuses_the_rest_as_added(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (_state, composer) = composer(cx);
        composer.update(cx, |c, cx| {
            with_limit(c, Some(20), cx);
            let key = c.current_key.clone();
            c.adopt_staged_attachments(key.clone(), files(15, 1024), cx);
            assert_eq!(c.staged().len(), 15);
            assert!(c.attachment_limit_row(cx).is_none(), "nothing left out yet");
            // Six more: five fit, the sixth stays out with a quiet note.
            c.adopt_staged_attachments(key.clone(), files(6, 1024), cx);
            assert_eq!(c.staged().len(), 20, "the draft keeps the first 20");
            assert!(c.failure.is_none(), "no error, just a note");
            let note = c.attachment_limit_row(cx).expect("the tray says why");
            assert_eq!(note.id().as_ref(), "cloud-attachment-limit");
            // Twenty is a message: Send isn't refused for its files.
            let limit = c.cloud_attachment_limit(cx).unwrap();
            assert_eq!(limit.fit(&[], c.staged().to_vec()).1, 0);
        });
    }

    #[gpui::test]
    fn eight_full_size_screenshots_fit_and_files_past_the_total_stay_out(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (_state, composer) = composer(cx);
        composer.update(cx, |c, cx| {
            with_limit(c, Some(20), cx);
            let key = c.current_key.clone();
            // The owner's eight Mac screenshots, about 34 MB together.
            c.adopt_staged_attachments(key.clone(), files(8, 4_400_000), cx);
            assert_eq!(c.staged().len(), 8);
            assert!(c.attachment_limit_row(cx).is_none());
            // Files past 200 MB together stay out, quietly.
            c.adopt_staged_attachments(key, files(10, 18 * 1024 * 1024), cx);
            let total: usize = c.staged().iter().map(|f| f.bytes().len()).sum();
            assert!(total <= zuse_protocol::cloud_assets::MAX_MESSAGE_BYTES);
            assert!(c.staged().len() < 18);
            assert!(c.failure.is_none());
            assert!(c.attachment_limit_row(cx).is_some());
        });
    }

    #[gpui::test]
    fn a_server_that_advertises_no_limit_gets_eight(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (_state, composer) = composer(cx);
        composer.update(cx, |c, cx| {
            with_limit(c, None, cx);
            assert_eq!(c.cloud_attachment_limit(cx).unwrap().files, 8);
            let key = c.current_key.clone();
            c.adopt_staged_attachments(key, files(9, 1024), cx);
            assert_eq!(c.staged().len(), 8);
            assert!(c.attachment_limit_row(cx).is_some());
        });
    }
}
