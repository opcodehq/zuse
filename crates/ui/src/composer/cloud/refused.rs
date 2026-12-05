//! A message its computer refused before it ran (its files were too large
//! together, too many, missing; the agent, model or access mode no longer
//! fits). It never reaches the transcript, so without this its bubble would
//! stay dimmed at the bottom of the chat as if still on its way.
//!
//! The newest such message gets a line under the chat: why, in a few words
//! (the full reason in its tooltip), with Edit (text and files back in the
//! draft) and Remove (the message leaves). Both drop its bubble.
//!
//! ```text
//! sent ─▶ admitted ─▶ computer refuses ─▶ line: "Too large together" · Edit · Remove
//!                                            ├─ Edit ─▶ bubble leaves, text + files in the draft
//!                                            └─ Remove ─▶ bubble leaves
//! ```
//!
//! Its files come from the copy kept for re-upload (see `reupload`); after a
//! restart only its text comes back.
use super::runtime_update::{Held, message_id};
use super::*;
use crate::transcript::RefusedLine;

/// How many refused messages keep their files for Edit.
const KEPT: usize = 4;

/// A refused message, from its command row.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::composer) struct Refused {
    command: String,
    message: String,
    text: Option<String>,
    code: String,
    /// Bytes of its server-held files, from the row.
    held_bytes: usize,
}

#[derive(Default)]
pub(in crate::composer) struct State {
    current: Option<Refused>,
    /// Files of refused messages, newest last (bounded).
    files: std::collections::VecDeque<Held>,
    /// Edited or removed here.
    settled: HashSet<String>,
}

/// The refusal's few words: what the line says before its tooltip.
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

fn mb(bytes: usize) -> usize {
    bytes.div_ceil(1024 * 1024)
}

impl Composer {
    /// The newest message its computer refused for a known reason, unless
    /// it was edited or removed here.
    pub(super) fn observe_cloud_refused(&mut self, admissions: &Value, cx: &mut Context<Self>) {
        let settled = &self.cloud.refused.settled;
        let found = admissions
            .as_array()
            .into_iter()
            .flatten()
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
            .max_by_key(|row| row["createdAt"].as_i64().unwrap_or_default())
            .map(|row| Refused {
                command: row["commandId"].as_str().unwrap_or_default().to_owned(),
                message: row["messageId"].as_str().unwrap_or_default().to_owned(),
                text: row["text"].as_str().map(str::to_owned),
                code: row["errorCode"].as_str().unwrap_or_default().to_owned(),
                held_bytes: row["attachments"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|a| a["sizeBytes"].as_u64())
                    .map(|n| n as usize)
                    .sum(),
            });
        if self.cloud.refused.current != found {
            self.cloud.refused.current = found;
            cx.notify();
        }
    }
    /// Keep a refused message's files for its Edit.
    pub(super) fn keep_refused_files(&mut self, held: Held) {
        let files = &mut self.cloud.refused.files;
        let id = message_id(&held.request).map(str::to_owned);
        files.retain(|kept| message_id(&kept.request).map(str::to_owned) != id);
        files.push_back(held);
        while files.len() > KEPT {
            files.pop_front();
        }
    }
    fn refused_files(&self, message: &str) -> Option<&Held> {
        self.cloud
            .refused
            .files
            .iter()
            .find(|held| message_id(&held.request) == Some(message))
    }
    /// The line under the chat for the refused message, while its bubble is
    /// still there (it never reached the transcript).
    pub(crate) fn cloud_refused_line(&self, cx: &App) -> Option<RefusedLine> {
        let refused = self.cloud.refused.current.as_ref()?;
        let state = self.state.read(cx);
        if state.transcript.iter().any(|entry| {
            entry.id == refused.message
                && !entry.parts.iter().any(|part| {
                    matches!(part, zuse_model::MessagePart::Text { id, .. } if id.starts_with("admission:"))
                })
        }) {
            return None;
        }
        let files = self.refused_files(&refused.message);
        let staged = files.map(|held| held.staged.as_slice()).unwrap_or_default();
        let bytes = if staged.is_empty() {
            refused.held_bytes
        } else {
            staged.iter().map(|file| file.bytes().len()).sum()
        };
        let mut reason = short_reason(&refused.code).to_owned();
        if refused.code == "cloud_command_assets_too_large" && bytes > 0 {
            // A computer that refuses this is on a runtime that takes 20 MB.
            reason = format!(
                "{reason} · {} MB of {} MB",
                mb(bytes),
                mb(zuse_protocol::cloud_assets::LEGACY_MAX_MESSAGE_BYTES)
            );
        }
        let detail = zuse_engine::cloud::task_commands::refusal_message(&refused.code)
            .unwrap_or("The computer couldn't take this message.")
            .to_owned();
        let detail = if staged.is_empty() {
            format!("{detail} Edit puts the text back in your draft.")
        } else {
            format!("{detail} Edit puts the text and files back in your draft.")
        };
        Some(RefusedLine {
            key: refused.command.clone().into(),
            reason: reason.into(),
            detail: detail.into(),
            thumbs: staged
                .iter()
                .map(|file| (file.name.clone().into(), file.image().cloned()))
                .collect(),
        })
    }
    /// Edit: the refused message leaves the chat; its text (and files, while
    /// this app still holds them) go back to the draft.
    pub(crate) fn edit_cloud_refused(&mut self, cx: &mut Context<Self>) {
        let Some(refused) = self.settle_cloud_refused(cx) else {
            return;
        };
        let held = self.refused_files(&refused.message).cloned();
        let text = held
            .as_ref()
            .and_then(|held| held.text.clone())
            .or(refused.text.clone())
            .map(|text| zuse_protocol::message_attachments::parse(&text).text)
            .unwrap_or_default();
        if !text.is_empty() {
            let current = self.input.read(cx).text().to_string();
            let merged = if current.trim().is_empty() {
                text
            } else {
                format!("{text}\n\n{current}")
            };
            self.input
                .update(cx, |input, cx| input.set_text(merged, cx));
        }
        if let Some(held) = held {
            let files = self
                .attachments
                .entry(self.current_key.clone())
                .or_default();
            for file in held.staged {
                if !files.iter().any(|existing| existing.id == file.id) {
                    files.push(file);
                }
            }
            self.sync_attachment_chips(cx);
        }
        self.cloud
            .refused
            .files
            .retain(|held| message_id(&held.request) != Some(refused.message.as_str()));
        self.focus_pending = true;
        cx.notify();
    }
    /// Remove: the refused message leaves the chat.
    pub(crate) fn remove_cloud_refused(&mut self, cx: &mut Context<Self>) {
        if let Some(refused) = self.settle_cloud_refused(cx) {
            self.cloud
                .refused
                .files
                .retain(|held| message_id(&held.request) != Some(refused.message.as_str()));
        }
        cx.notify();
    }
    fn settle_cloud_refused(&mut self, cx: &mut Context<Self>) -> Option<Refused> {
        let refused = self.cloud.refused.current.take()?;
        self.cloud.refused.settled.insert(refused.command.clone());
        if let Some(task) = &self.cloud.native {
            let session = task.target.initial_session.clone();
            let message = refused.message.clone();
            self.state.update(cx, |state, cx| {
                state.remove_admission_message(&session, &message);
                cx.notify();
            });
        }
        // The status line said the same; it has been dealt with.
        self.failure = None;
        cx.emit(ComposerEvent::CloudLaunchChanged);
        Some(refused)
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

    fn sent(c: &mut Composer, cx: &mut Context<Composer>) {
        let request = json!({"commandId":"cmd-1","action":{"type":"submit","messageId":"msg-1"}});
        c.keep_cloud_files(
            &request,
            Some("you see how good these onboarding is?".into()),
            (0..8).map(|i| png(&format!("shot-{i}.png"))).collect(),
        );
        c.push_cloud_echo(
            "session",
            "msg-1",
            "you see how good these onboarding is?",
            cx,
        );
    }

    fn refused_rows() -> Value {
        json!([{"commandId":"cmd-1","messageId":"msg-1","executionState":"failed",
            "errorCode":"cloud_command_assets_too_large","createdAt":5,
            "text":"you see how good these onboarding is?"}])
    }

    #[gpui::test]
    fn a_refused_message_shows_why_with_edit_and_remove(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (state, composer) = composer(cx);
        composer.update(cx, |c, cx| {
            sent(c, cx);
            c.apply_cloud_admission_activity(&refused_rows(), cx);
            let line = c.cloud_refused_line(cx).expect("the refusal has its line");
            // Eight unshrunk screenshots, about 34 MB, on a 20 MB runtime.
            assert_eq!(line.reason.as_ref(), "Too large together · 34 MB of 20 MB");
            assert!(line.detail.contains("too large together"));
            assert_eq!(line.thumbs.len(), 8);
        });
        assert_eq!(echoes(&state, cx), 1);
        composer.update(cx, |c, cx| c.remove_cloud_refused(cx));
        composer.update(cx, |c, cx| {
            assert!(c.cloud_refused_line(cx).is_none(), "Remove settles it");
            assert!(c.staged().is_empty(), "Remove keeps nothing in the draft");
            // A later read of the same rows doesn't bring it back.
            c.apply_cloud_admission_activity(&refused_rows(), cx);
            assert!(c.cloud_refused_line(cx).is_none());
        });
        assert_eq!(echoes(&state, cx), 0, "its bubble leaves the chat");
    }

    #[gpui::test]
    fn edit_puts_a_refused_message_back_in_the_draft(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (state, composer) = composer(cx);
        composer.update(cx, |c, cx| {
            sent(c, cx);
            c.apply_cloud_admission_activity(&refused_rows(), cx);
            c.edit_cloud_refused(cx);
        });
        composer.update(cx, |c, cx| {
            assert!(c.cloud_refused_line(cx).is_none());
            assert_eq!(
                c.input.read(cx).text().to_string(),
                "you see how good these onboarding is?"
            );
            assert_eq!(c.staged().len(), 8, "its files come back too");
        });
        assert_eq!(echoes(&state, cx), 0);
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
