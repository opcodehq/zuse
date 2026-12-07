//! A cloud message whose delivery the server couldn't confirm. Until it is
//! reviewed the server refuses new runs on the conversation, so instead of a
//! dead end the message shows "Didn't go through" with Retry and Discard.
//!
//! Both send `review-unknown` for the message's command. The server never
//! runs a reviewed unknown later (it is terminal and never redispatched), so
//! Retry then sends the same text as a new message. A message that already
//! has a reply may have run; it only offers Dismiss, never a resend.
//!
//! It never blocks a new message. Send reviews it first, then sends what was
//! typed; the lost message stays in the chat, files included, with Retry and
//! Dismiss, so nothing of it is dropped or resent unasked:
//!
//! ```text
//! lost ─ Send "new" ─▶ review-unknown(lost) ─▶ submit "new"
//!                       └─ lost stays: Didn't go through · [Retry] [Dismiss]
//! ```
//!
//! The server also records why a turn failed or ended unknown as a fixed
//! class (`failureClass`: model at capacity, agent sign-in, a stalled turn…).
//! The row names it, and a newest turn that *failed* for such a reason with
//! nothing in the transcript saying so (the server ended it, or the computer
//! lost it) gets the same row with Retry, which sends the text again.
use super::*;
use crate::composer::tray::{TrayPill, TrayTone, tray_text_action};
use zuse_protocol::cloud_task_commands::TASK_UNKNOWN_OUTCOME_PREFIX;
use zuse_protocol::failure_class::{FailureClass, Wording};

#[derive(Clone, Debug, PartialEq)]
pub(in crate::composer) struct Unknown {
    pub(in crate::composer) command: String,
    pub(in crate::composer) message: Option<String>,
    pub(in crate::composer) text: Option<String>,
    attachments: Value,
    /// Why it failed or ended unknown, from the server's fixed vocabulary.
    pub(in crate::composer) class: Option<FailureClass>,
}
impl Unknown {
    fn from_row(row: &Value) -> Self {
        Unknown {
            command: row["commandId"].as_str().unwrap_or_default().to_owned(),
            message: row["messageId"]
                .as_str()
                .filter(|id| !id.is_empty())
                .map(str::to_owned),
            text: row["text"].as_str().map(str::to_owned),
            attachments: row.get("attachments").cloned().unwrap_or(json!([])),
            class: serde_json::from_value(row["failureClass"].clone()).ok(),
        }
    }
    /// The class's title and next step, when it has specific wording.
    fn wording(&self) -> Option<Wording> {
        self.class.and_then(FailureClass::wording)
    }
}

#[derive(Default)]
pub(in crate::composer) struct State {
    pub(in crate::composer) current: Option<Unknown>,
    /// Retry, Discard or a new Send's review in flight, and its message.
    review: Option<(Task<()>, Unknown, Review)>,
    /// Reviewed here; a history read from before the review can't bring it back.
    reviewed: HashSet<String>,
    /// Recent admitted runs by command, so Retry resends the same files and settings.
    sent: std::collections::VecDeque<(String, Value)>,
    /// The newest message, when it failed for a known reason (see above).
    pub(in crate::composer) failed: Option<Unknown>,
    /// Failed messages retried or dismissed here.
    settled_failures: HashSet<String>,
    /// A lost message reviewed so a newer one could be sent. It stays in the
    /// chat with Retry and Dismiss.
    pub(in crate::composer) superseded: Option<Unknown>,
}

/// What reviewing an unknown message is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Review {
    /// Drop it; its text returns to the draft.
    Discard,
    /// Send it again as a new message.
    Retry,
    /// Clear the way for a newer message, which is sent next; it stays shown.
    Supersede,
}

/// `text` with `attachments` (server asset records) as the file references a
/// message bubble shows. Files without a valid record are left out.
fn with_files(text: &str, attachments: &Value) -> String {
    let refs: Vec<String> = attachments
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|asset| {
            let asset = serde_json::from_value(asset.clone()).ok()?;
            zuse_engine::cloud::task_commands::asset_ref(&asset).ok()
        })
        .collect();
    zuse_protocol::message_attachments::with_attachments(text, &refs)
}

impl Composer {
    /// Remember an admitted run so a later Retry can resend it as it was.
    pub(super) fn remember_cloud_run(&mut self, request: &Value) {
        let Some(command) = request["commandId"].as_str() else {
            return;
        };
        let sent = &mut self.cloud.unknown.sent;
        sent.push_back((command.to_owned(), request.clone()));
        while sent.len() > 16 {
            sent.pop_front();
        }
    }
    /// The newest message the server still holds as outcome-unknown, and the
    /// newest message when it failed for a known reason.
    pub(super) fn observe_cloud_unknown(&mut self, admissions: &Value, cx: &mut Context<Self>) {
        let reviewed = &self.cloud.unknown.reviewed;
        let rows = admissions.as_array().map(Vec::as_slice).unwrap_or_default();
        let found = rows
            .iter()
            .filter(|row| {
                row["executionState"] == "outcome-unknown"
                    && row["unknownReviewed"] != true
                    && row["commandId"]
                        .as_str()
                        .is_some_and(|command| !command.is_empty() && !reviewed.contains(command))
            })
            .max_by_key(|row| row["createdAt"].as_i64().unwrap_or_default())
            .map(Unknown::from_row);
        let settled = &self.cloud.unknown.settled_failures;
        let failed = rows
            .iter()
            .filter(|row| row["messageId"].as_str().is_some_and(|id| !id.is_empty()))
            .max_by_key(|row| row["createdAt"].as_i64().unwrap_or_default())
            .filter(|row| {
                row["executionState"] == "failed"
                    && row["commandId"]
                        .as_str()
                        .is_some_and(|command| !command.is_empty() && !settled.contains(command))
            })
            .map(Unknown::from_row)
            .filter(|failed| failed.wording().is_some() && failed.text.is_some());
        if self.cloud.unknown.current != found || self.cloud.unknown.failed != failed {
            if let Some(found) = found.as_ref() {
                self.show_cloud_unknown_files(found, cx);
            }
            self.cloud.unknown.current = found;
            self.cloud.unknown.failed = failed;
            cx.notify();
        }
    }
    /// The lost message's bubble shows its files. While the computer's live
    /// transcript is connected the bubble is this app's echo, which carried
    /// only the text; the server's record names the files.
    fn show_cloud_unknown_files(&mut self, unknown: &Unknown, cx: &mut Context<Self>) {
        let (Some(message), Some(text), Some(task)) = (
            unknown.message.as_deref(),
            unknown.text.as_deref(),
            self.cloud.native.as_ref(),
        ) else {
            return;
        };
        if unknown
            .attachments
            .as_array()
            .is_none_or(|files| files.is_empty())
        {
            return;
        }
        let session = task.target.initial_session.clone();
        let text = with_files(text, &unknown.attachments);
        self.state.update(cx, |state, cx| {
            if state.transcript.iter().any(|entry| entry.id == message) {
                // Saved history already shows it from the same record.
                return;
            }
            let created_at = state
                .pending_echoes()
                .iter()
                .find(|echo| echo.id == message)
                .map_or_else(
                    || chrono::Utc::now().timestamp_millis(),
                    |echo| echo.created_at,
                );
            let echo = state.user_echo(message, format!("text:{message}"), text, created_at);
            state.upsert_echo(&session, echo);
            cx.notify();
        });
    }
    /// True only while Retry, Discard or a review for a new Send is a moment
    /// away; the draft stays put. A lost earlier message never blocks Send:
    /// see [`Self::supersede_cloud_unknown`].
    pub(super) fn cloud_unknown_blocks_send(&self) -> bool {
        self.cloud.unknown.review.is_some()
    }
    /// The pending message is a new run while an earlier message is lost.
    /// The server admits no run until that one is reviewed, so review it
    /// first; the pending message is sent once it is. True when the send now
    /// waits for that review.
    pub(super) fn supersede_cloud_unknown(&mut self, cx: &mut Context<Self>) -> bool {
        let run = self.cloud.pending_native.as_ref().is_some_and(|request| {
            request["action"]["type"] == "submit" && request["action"]["payload"]["kind"] == "run"
        });
        let Some(unknown) = self.cloud.unknown.current.clone().filter(|_| run) else {
            return false;
        };
        self.review_cloud_unknown(unknown, Review::Supersede, cx);
        true
    }
    pub(super) fn cloud_unknown_retrying(&self) -> bool {
        self.cloud
            .unknown
            .review
            .as_ref()
            .is_some_and(|(_, _, review)| *review != Review::Discard)
    }
    /// The message got a reply, so it may have run: never resend it.
    fn cloud_unknown_ran(&self, unknown: &Unknown, cx: &App) -> bool {
        unknown.message.as_deref().is_some_and(|message| {
            zuse_viewport::cloud_response_started(&self.state.read(cx).transcript, message)
        })
    }
    fn cloud_unknown_can_retry(&self, unknown: &Unknown, cx: &App) -> bool {
        unknown.message.is_some() && unknown.text.is_some() && !self.cloud_unknown_ran(unknown, cx)
    }
    pub(in crate::composer) fn cloud_unknown_row(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<TrayPill> {
        if self.cloud.unknown.review.is_some() {
            return None;
        }
        let Some(unknown) = self.cloud.unknown.current.as_ref() else {
            return self
                .cloud_superseded_row(theme, cx)
                .or_else(|| self.cloud_failed_row(theme, cx));
        };
        let retry = self.cloud_unknown_can_retry(unknown, cx);
        let pill = if retry {
            let text = unknown.text.as_deref().unwrap_or_default().trim();
            let (title, subtitle) = match unknown.wording() {
                Some(Wording { title, next }) => (title, next.to_owned()),
                None => ("Didn't go through", format!("“{text}”")),
            };
            TrayPill::new("cloud-unknown-outcome", title)
                .subtitle(subtitle)
                .action(
                    tray_text_action("retry-cloud-unknown", "Retry", None, theme)
                        .on_click(cx.listener(|this, _, _, cx| this.retry_cloud_unknown(cx))),
                )
        } else if unknown.message.is_some() {
            TrayPill::new(
                "cloud-unknown-outcome",
                unknown
                    .wording()
                    .map_or("Couldn't confirm this message", |wording| wording.title),
            )
            .subtitle("It may have run. Check its reply.")
        } else {
            TrayPill::new("cloud-unknown-outcome", "Couldn't confirm the last action")
        };
        Some(
            pill.tone(TrayTone::Warning)
                .glyph(crate::icons::ALERT_CIRCLE)
                .action(
                    tray_text_action(
                        "discard-cloud-unknown",
                        if retry { "Discard" } else { "Dismiss" },
                        None,
                        theme,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.discard_cloud_unknown(cx))),
                ),
        )
    }
    /// A lost message a newer one was sent past: it can still be sent again.
    fn cloud_superseded_row(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<TrayPill> {
        let lost = self.cloud.unknown.superseded.as_ref()?;
        let text = lost.text.as_deref().unwrap_or_default().trim();
        let (title, subtitle) = match lost.wording() {
            Some(Wording { title, next }) => (title, next.to_owned()),
            None => ("Didn't go through", format!("“{text}”")),
        };
        Some(
            TrayPill::new("cloud-superseded", title)
                .subtitle(subtitle)
                .tone(TrayTone::Warning)
                .glyph(crate::icons::ALERT_CIRCLE)
                .action(
                    tray_text_action("retry-cloud-superseded", "Retry", None, theme)
                        .on_click(cx.listener(|this, _, _, cx| this.retry_cloud_superseded(cx))),
                )
                .action(
                    tray_text_action("dismiss-cloud-superseded", "Dismiss", None, theme)
                        .on_click(cx.listener(|this, _, _, cx| this.dismiss_cloud_superseded(cx))),
                ),
        )
    }
    /// Send a lost message a newer one went past again, as a new message. It
    /// was already reviewed, so it goes straight out.
    pub(in crate::composer) fn retry_cloud_superseded(&mut self, cx: &mut Context<Self>) {
        let Some(lost) = self.cloud.unknown.superseded.clone() else {
            return;
        };
        if self.cloud.unknown.review.is_some() || self.cloud.task.is_some() {
            return;
        }
        let Some((request, text, session, message)) = self.cloud_resend_request(&lost, cx) else {
            return;
        };
        self.cloud.unknown.superseded = None;
        self.cloud.pending_native = Some(request);
        self.cloud.native_take = Some(DraftTake::from_prompt(&text, Vec::new(), &message));
        self.failure = None;
        if let Some(old) = lost.message.as_deref() {
            self.state.update(cx, |state, cx| {
                state.remove_admission_message(&session, old);
                cx.notify();
            });
        }
        self.push_cloud_echo(
            &session,
            &message,
            &with_files(&text, &lost.attachments),
            cx,
        );
        self.dispatch_cloud_task(cx);
    }
    pub(in crate::composer) fn dismiss_cloud_superseded(&mut self, cx: &mut Context<Self>) {
        let Some(lost) = self.cloud.unknown.superseded.take() else {
            return;
        };
        if let (Some(message), Some(task)) = (lost.message.as_deref(), &self.cloud.native) {
            let session = task.target.initial_session.clone();
            self.state.update(cx, |state, _| {
                state.remove_admission_message(&session, message);
            });
        }
        cx.notify();
    }
    /// The newest message failed for a known reason that nothing else in the
    /// conversation explains: say why, with Retry and Dismiss.
    fn cloud_failed_row(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<TrayPill> {
        let failed = self.cloud.unknown.failed.as_ref()?;
        let Wording { title, next } = failed.wording()?;
        {
            let state = self.state.read(cx);
            // The agent's own error is in the transcript: its row says it.
            if crate::composer::tray::latest_transcript_error(&state.transcript).is_some() {
                return None;
            }
        }
        if self.run_live(cx) {
            return None;
        }
        Some(
            TrayPill::new("cloud-failed-turn", title)
                .subtitle(next)
                .tone(TrayTone::Warning)
                .glyph(crate::icons::ALERT_CIRCLE)
                .action(
                    tray_text_action("retry-cloud-failed", "Retry", None, theme)
                        .on_click(cx.listener(|this, _, _, cx| this.retry_cloud_failed(cx))),
                )
                .action(
                    tray_text_action("dismiss-cloud-failed", "Dismiss", None, theme)
                        .on_click(cx.listener(|this, _, _, cx| this.dismiss_cloud_failed(cx))),
                ),
        )
    }
    /// Send a failed message's text again as a new message. A failed turn is
    /// terminal and holds nothing, so there is nothing to review first.
    pub(in crate::composer) fn retry_cloud_failed(&mut self, cx: &mut Context<Self>) {
        let Some(failed) = self.cloud.unknown.failed.clone() else {
            return;
        };
        if self.cloud.unknown.review.is_some() || self.cloud.task.is_some() {
            return;
        }
        let Some((request, text, session, message)) = self.cloud_resend_request(&failed, cx) else {
            return;
        };
        self.cloud
            .unknown
            .settled_failures
            .insert(failed.command.clone());
        self.cloud.unknown.failed = None;
        self.cloud.pending_native = Some(request);
        self.cloud.native_take = Some(DraftTake::from_prompt(&text, Vec::new(), &message));
        self.failure = None;
        self.push_cloud_echo(
            &session,
            &message,
            &with_files(&text, &failed.attachments),
            cx,
        );
        self.dispatch_cloud_task(cx);
    }
    pub(in crate::composer) fn dismiss_cloud_failed(&mut self, cx: &mut Context<Self>) {
        if let Some(failed) = self.cloud.unknown.failed.take() {
            self.cloud.unknown.settled_failures.insert(failed.command);
            cx.notify();
        }
    }
    /// A new message carrying `original`'s text, files and settings under a
    /// new identity: `(request, text, session, message id)`. Says why and
    /// returns `None` when it can't be built now.
    fn cloud_resend_request(
        &mut self,
        original: &Unknown,
        cx: &mut Context<Self>,
    ) -> Option<(Value, String, String, String)> {
        if self.cloud.pending_native.is_some() {
            // A newer send's delivery is still unconfirmed; its own retry
            // keeps that identity, so it goes first.
            self.failure = Some(
                "Send your draft again first; its delivery isn't confirmed yet. Then Retry.".into(),
            );
            self.failure_key = None;
            cx.notify();
            return None;
        }
        let task = self.cloud.native.as_ref()?;
        let session = task.target.initial_session.clone();
        let wake = task.wake;
        let text = original.text.clone().unwrap_or_default();
        let command = uuid::Uuid::new_v4().to_string();
        let message = uuid::Uuid::new_v4().to_string();
        let saved = self
            .cloud
            .unknown
            .sent
            .iter()
            .find(|(sent, _)| *sent == original.command)
            .map(|(_, request)| request.clone());
        let request = if let Some(mut request) = saved {
            // The same prompt, files and settings under a new identity.
            request["commandId"] = json!(command);
            request["action"]["messageId"] = json!(message);
            request["action"]["payload"]["messageId"] = json!(message);
            request["wake"] = json!(wake::intent(false, wake));
            request
        } else {
            let Some(resolved) = self.pickers.read(cx).cloud_task_choice() else {
                self.failure = Some(
                    "This task's saved agent settings are not available yet. Try again in a moment."
                        .into(),
                );
                cx.notify();
                return None;
            };
            let (Some(harness), Some(model)) = (resolved.harness, resolved.model.clone()) else {
                self.failure =
                    Some("Choose an available agent and model for this task, then Retry.".into());
                cx.notify();
                return None;
            };
            let sandbox = resolved.sandbox;
            json!({"commandId":command,"sessionId":session,"wake":wake::intent(false, wake),
            "action":{"type":"submit","messageId":message,"attachments":original.attachments,
                "payload":{"kind":"run","messageId":message,"request":{
                    "prompt":text,"harness":harness,"model":model,"reasoning":resolved.reasoning,
                    "modelOptions":resolved.model_options,"cwd":".","sandbox":sandbox,
                    "autoApprove":sandbox==SandboxLevel::DangerFullAccess,"resume":null,"attachments":[]
                }}}})
        };
        Some((request, text, session, message))
    }
    /// Review the unknown message, then send its text again as a new message.
    /// It joins the conversation at once, like any Send.
    pub(in crate::composer) fn retry_cloud_unknown(&mut self, cx: &mut Context<Self>) {
        let Some(unknown) = self.cloud.unknown.current.clone() else {
            return;
        };
        if self.cloud.unknown.review.is_some()
            || self.cloud.task.is_some()
            || !self.cloud_unknown_can_retry(&unknown, cx)
        {
            return;
        }
        let Some((request, text, session, message)) = self.cloud_resend_request(&unknown, cx)
        else {
            return;
        };
        self.cloud.pending_native = Some(request);
        self.cloud.native_take = Some(DraftTake::from_prompt(&text, Vec::new(), &message));
        self.failure = None;
        self.state.update(cx, |state, cx| {
            if let Some(old) = unknown.message.as_deref() {
                state.remove_admission_message(&session, old);
            }
            cx.notify();
        });
        self.push_cloud_echo(
            &session,
            &message,
            &with_files(&text, &unknown.attachments),
            cx,
        );
        self.review_cloud_unknown(unknown, Review::Retry, cx);
    }
    /// Review the unknown message and drop it; its text returns to an empty
    /// draft so nothing typed is lost.
    pub(in crate::composer) fn discard_cloud_unknown(&mut self, cx: &mut Context<Self>) {
        let Some(unknown) = self.cloud.unknown.current.clone() else {
            return;
        };
        if self.cloud.unknown.review.is_some() {
            return;
        }
        let restore = self.cloud_unknown_can_retry(&unknown, cx);
        if let Some(text) = unknown.text.as_deref().filter(|_| restore)
            && self.input.read(cx).text().is_empty()
        {
            let take = DraftTake::from_prompt(text, Vec::new(), &unknown.command);
            let key = self.current_key.clone();
            self.return_draft(take, &key, &[], None, cx);
        }
        if let (Some(message), Some(task)) = (unknown.message.as_deref(), &self.cloud.native) {
            let session = task.target.initial_session.clone();
            self.state.update(cx, |state, cx| {
                state.remove_admission_message(&session, message);
                cx.notify();
            });
        }
        self.failure = None;
        self.review_cloud_unknown(unknown, Review::Discard, cx);
    }
    fn review_cloud_unknown(&mut self, unknown: Unknown, review: Review, cx: &mut Context<Self>) {
        let Some(task) = self.cloud.native.as_ref() else {
            return;
        };
        let target = task.target.clone();
        let request = json!({"commandId":uuid::Uuid::new_v4().to_string(),"sessionId":target.initial_session,
            "action":{"type":"review-unknown","interruptedCommandId":unknown.command}});
        let reviewing = unknown.clone();
        let work = cx.spawn(async move |this, cx| {
            let result = target
                .controller
                .client()
                .call_scoped(
                    methods::CLOUD_TASK_COMMAND,
                    json!({"workspaceId":target.workspace,"expectedAccountId":target.subject,
                        "expectedOrganizationId":target.organization,"request":request}),
                )
                .await;
            let reviewed = match &result {
                Ok(value) => {
                    value["accountId"] == target.subject
                        && value["organizationId"].as_str() == target.organization.as_deref()
                        && value["data"]["reviewed"] == true
                }
                // Someone else already reviewed it: it won't run either way.
                Err(zuse_rpc::RpcError::Capability(code)) => {
                    code.strip_prefix(TASK_UNKNOWN_OUTCOME_PREFIX) == Some("not-found")
                }
                Err(_) => false,
            };
            let _ = this.update(cx, |this, cx| {
                this.cloud.unknown.review = None;
                if reviewed {
                    this.cloud.unknown.reviewed.insert(unknown.command.clone());
                    if this
                        .cloud
                        .unknown
                        .current
                        .as_ref()
                        .is_some_and(|current| current.command == unknown.command)
                    {
                        this.cloud.unknown.current = None;
                    }
                    if review == Review::Supersede {
                        // It stays in the chat, still offered to send again,
                        // unless it may already have run.
                        if this.cloud_unknown_can_retry(&unknown, cx) {
                            this.cloud.unknown.superseded = Some(unknown.clone());
                        }
                    } else if let Some(message) = unknown.message.as_deref() {
                        let session = target.initial_session.clone();
                        this.state.update(cx, |state, cx| {
                            state.remove_admission_message(&session, message);
                            cx.notify();
                        });
                    }
                    if review == Review::Discard {
                        cx.emit(ComposerEvent::CloudLaunchChanged);
                    } else {
                        this.dispatch_cloud_task(cx);
                    }
                } else {
                    let error = match result {
                        Err(error) => error.to_string(),
                        Ok(_) => "the server didn't confirm it.".into(),
                    };
                    let failure: SharedString = match review {
                        Review::Supersede => format!("Couldn't send: {error}"),
                        Review::Retry => format!("Couldn't retry the message: {error}"),
                        Review::Discard => format!("Couldn't discard the message: {error}"),
                    }
                    .into();
                    if review == Review::Supersede {
                        // Nothing was sent: the new message returns to the
                        // draft with its files. The notice also carries its
                        // text when a newer draft keeps the editor.
                        this.return_native_send(Some(failure.clone()), cx);
                        this.cloud.pending_native = None;
                        this.cloud.native_take = None;
                    } else if review == Review::Retry {
                        // Nothing was sent: the new copy leaves, the message
                        // keeps its Retry and Discard.
                        if let Some(message) = this
                            .cloud
                            .pending_native
                            .as_ref()
                            .and_then(|request| request["action"]["messageId"].as_str())
                            .map(str::to_owned)
                        {
                            let session = target.initial_session.clone();
                            this.state
                                .update(cx, |state, _| state.remove_echo(&session, &message));
                        }
                        this.cloud.pending_native = None;
                        this.cloud.native_take = None;
                    } else if let Some(text) = unknown.text.as_deref() {
                        // It keeps its Discard, so what went back to the
                        // draft comes out again.
                        let take = DraftTake::from_prompt(text, Vec::new(), &unknown.command);
                        if this.input.read(cx).text() == take.text() {
                            this.input.update(cx, |input, cx| input.set_text("", cx));
                        }
                        let key = this.current_key.clone();
                        this.state.update(cx, |state, cx| {
                            for context in &take.contexts {
                                state.remove_context_source(&key, &context.source_key);
                            }
                            cx.notify();
                        });
                    }
                    if review != Review::Supersede {
                        this.failure = Some(failure);
                        this.failure_key = None;
                    }
                    // A history read brings the message back if it is still there.
                    cx.emit(ComposerEvent::CloudLaunchChanged);
                }
                cx.notify();
            });
        });
        self.cloud.unknown.review = Some((work, reviewing, review));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_message_with_an_unknown_outcome_counts_as_unsent_input(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| AppState::new());
        let composer = cx.new(|cx| Composer::new(state, cx));
        composer.update(cx, |composer, cx| {
            composer.cloud.unknown.current = Some(Unknown {
                command: "lost".into(),
                message: Some("lost-message".into()),
                text: Some("Fix the build".into()),
                attachments: json!([]),
                class: None,
            });
            assert!(composer.unsent_input_key(cx).is_some());
            composer.cloud.unknown.current = None;
            assert_eq!(composer.unsent_input_key(cx), None);
        });
    }

    /// A cloud task composer whose RPC requests land in the returned channel.
    fn composer_with_requests(
        cx: &mut gpui::TestAppContext,
    ) -> (
        Entity<Composer>,
        Entity<AppState>,
        tokio::sync::mpsc::Receiver<String>,
        tokio::sync::mpsc::Sender<String>,
    ) {
        let (send, receive) = tokio::sync::mpsc::channel(16);
        let (replies_tx, replies) = tokio::sync::mpsc::channel(16);
        let send = crate::composer::computers::answering_primary_claims(send, replies_tx.clone());
        let controller =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, replies));
        let state = cx.new(|_| {
            let mut state = crate::state::AppState::new();
            state.apply_cloud_account(json!({"user":{"id":"owner"},"orgId":null}));
            state.selected_chat = Some("session".into());
            state
        });
        let composer = cx.new(|cx| Composer::new(state.clone(), cx));
        composer.update(cx, |c, cx| {
            let target = crate::state::CloudTarget {
                controller,
                subject: "owner".into(),
                organization: None,
                workspace: "task".into(),
                initial_session: "session".into(),
            };
            c.set_cloud_task(
                target,
                json!({"agent":"codex","model":"gpt-6.1-sol","runtimeMode":"full-access"}),
                cx,
            );
        });
        (composer, state, receive, replies_tx)
    }
    fn unknown_rows() -> Value {
        json!([{"sessionId":"session","commandId":"lost","messageId":"lost-message","text":"Fix the build",
            "attachments":[],"createdAt":1,"executionState":"outcome-unknown","unknownReviewed":false}])
    }
    /// The next request the composer sent, if any.
    fn next(requests: &mut tokio::sync::mpsc::Receiver<String>) -> Option<Value> {
        requests
            .try_recv()
            .ok()
            .map(|line| serde_json::from_str(line.trim()).expect("request frame"))
    }
    fn reply(
        runtime: &tokio::runtime::Runtime,
        replies: &tokio::sync::mpsc::Sender<String>,
        frame: Value,
    ) {
        runtime
            .block_on(replies.send(format!("{frame}\n")))
            .unwrap();
    }
    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }
    fn settle(cx: &mut gpui::TestAppContext, runtime: &tokio::runtime::Runtime) {
        // The RPC client routes replies on this thread's runtime; drive both
        // executors so no other thread wakes the deterministic scheduler.
        for _ in 0..8 {
            cx.run_until_parked();
            runtime.block_on(async { tokio::task::yield_now().await });
        }
        cx.run_until_parked();
    }

    #[gpui::test]
    fn retry_reviews_the_unknown_message_then_sends_it_again(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (composer, state, mut requests, replies) = composer_with_requests(cx);
        composer.update(cx, |c, cx| {
            c.observe_cloud_unknown(&unknown_rows(), cx);
            assert_eq!(
                c.cloud.unknown.current.as_ref().map(|u| u.command.as_str()),
                Some("lost")
            );
            c.retry_cloud_unknown(cx);
            assert_eq!(
                c.cloud_activity(),
                Some("Sending message…"),
                "Retry shows progress at once"
            );
            let echoed = state.read(cx).pending_echoes().iter().any(|entry| {
                matches!(&entry.parts[..], [zuse_model::MessagePart::Text { text, .. }] if text == "Fix the build")
            });
            assert!(echoed, "the retried message joins the chat at once");
        });
        settle(cx, &runtime);
        let review = next(&mut requests).expect("review request sent");
        assert_eq!(review["method"], methods::CLOUD_TASK_COMMAND);
        assert_eq!(
            review["params"]["request"]["action"],
            json!({"type":"review-unknown","interruptedCommandId":"lost"})
        );
        assert!(
            next(&mut requests).is_none(),
            "nothing resends before the review"
        );
        reply(
            &runtime,
            &replies,
            json!({"id":review["id"],"ok":{"accountId":"owner","organizationId":null,
                "data":{"reviewed":true,"interruptedCommandId":"lost","commandId":review["params"]["request"]["commandId"],"durablyAdmitted":true}}}),
        );
        settle(cx, &runtime);
        let resend = next(&mut requests).expect("the message is sent again");
        let action = &resend["params"]["request"]["action"];
        assert_eq!(action["type"], "submit");
        assert_eq!(action["payload"]["request"]["prompt"], "Fix the build");
        assert_ne!(action["messageId"], "lost-message");
        assert_ne!(resend["params"]["request"]["commandId"], "lost");
        composer.update(cx, |c, cx| {
            assert!(c.cloud.unknown.current.is_none());
            // A history read from before the review can't bring it back.
            c.observe_cloud_unknown(&unknown_rows(), cx);
            assert!(c.cloud.unknown.current.is_none());
            c.cloud.task = None;
        });
    }

    #[gpui::test]
    fn an_unknown_message_names_why_it_did_not_go_through(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (composer, _state, _requests, _replies) = composer_with_requests(cx);
        let mut rows = unknown_rows();
        rows[0]["errorCode"] = json!("model_capacity");
        rows[0]["failureClass"] = json!("model_capacity");
        composer.update(cx, |c, cx| {
            c.observe_cloud_unknown(&rows, cx);
            let unknown = c.cloud.unknown.current.clone().expect("held for review");
            assert_eq!(unknown.class, Some(FailureClass::ModelCapacity));
            assert_eq!(unknown.wording(), FailureClass::ModelCapacity.wording());
            assert!(c.cloud.unknown.failed.is_none(), "unknown is not failed");
            c.cloud.task = None;
        });
    }

    fn failed_rows(class: Option<&str>, code: &str) -> Value {
        json!([
            {"sessionId":"session","commandId":"earlier","messageId":"earlier-message","text":"Plan it",
                "attachments":[],"createdAt":1,"executionState":"completed","unknownReviewed":false},
            {"sessionId":"session","commandId":"stuck","messageId":"stuck-message","text":"Run the build",
                "attachments":[],"createdAt":2,"executionState":"failed","unknownReviewed":false,
                "errorCode":code,"failureClass":class}
        ])
    }

    #[gpui::test]
    fn a_stalled_turn_offers_retry_and_resends_without_review(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (composer, _state, mut requests, _replies) = composer_with_requests(cx);
        composer.update(cx, |c, cx| {
            c.observe_cloud_unknown(&failed_rows(Some("stalled"), "stalled"), cx);
            let failed = c
                .cloud
                .unknown
                .failed
                .clone()
                .expect("the stalled turn shows");
            assert_eq!(failed.command, "stuck");
            assert_eq!(failed.class, Some(FailureClass::Stalled));
            assert!(c.cloud.unknown.current.is_none(), "nothing to review");
            assert!(
                !c.cloud_unknown_blocks_send(),
                "a failed turn never blocks Send"
            );
            c.retry_cloud_failed(cx);
            assert!(c.cloud.unknown.failed.is_none());
            // A history read from before the retry can't bring it back.
            c.observe_cloud_unknown(&failed_rows(Some("stalled"), "stalled"), cx);
            assert!(c.cloud.unknown.failed.is_none());
        });
        settle(cx, &runtime);
        let resend = next(&mut requests).expect("the message is sent again");
        let action = &resend["params"]["request"]["action"];
        assert_eq!(action["type"], "submit", "no review-unknown first");
        assert_eq!(action["payload"]["request"]["prompt"], "Run the build");
        assert_ne!(action["messageId"], "stuck-message");
        composer.update(cx, |c, _| c.cloud.task = None);
    }

    #[gpui::test]
    fn only_a_newest_failure_with_a_known_class_shows(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (composer, _state, _requests, _replies) = composer_with_requests(cx);
        composer.update(cx, |c, cx| {
            // An older runtime's code, or a refusal the activity line explains.
            c.observe_cloud_unknown(&failed_rows(Some("unknown"), "agent-turn-failed"), cx);
            assert!(c.cloud.unknown.failed.is_none());
            c.observe_cloud_unknown(&failed_rows(None, "cloud_command_upload_missing"), cx);
            assert!(c.cloud.unknown.failed.is_none());
            // A later message supersedes the failure.
            let mut rows = failed_rows(Some("runtime_lost"), "runtime-process-lost");
            rows[0]["createdAt"] = json!(3);
            c.observe_cloud_unknown(&rows, cx);
            assert!(c.cloud.unknown.failed.is_none());
            // Dismiss keeps it gone.
            c.observe_cloud_unknown(
                &failed_rows(Some("runtime_lost"), "runtime-process-lost"),
                cx,
            );
            assert!(c.cloud.unknown.failed.is_some());
            c.dismiss_cloud_failed(cx);
            c.observe_cloud_unknown(
                &failed_rows(Some("runtime_lost"), "runtime-process-lost"),
                cx,
            );
            assert!(c.cloud.unknown.failed.is_none());
        });
    }

    #[gpui::test]
    fn discard_reviews_the_unknown_message_and_restores_its_text(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (composer, _state, mut requests, replies) = composer_with_requests(cx);
        composer.update(cx, |c, cx| {
            c.observe_cloud_unknown(&unknown_rows(), cx);
            c.discard_cloud_unknown(cx);
            assert_eq!(
                c.input.read(cx).text(),
                "Fix the build",
                "text returns at once"
            );
        });
        settle(cx, &runtime);
        let review = next(&mut requests).expect("review request sent");
        assert_eq!(
            review["params"]["request"]["action"],
            json!({"type":"review-unknown","interruptedCommandId":"lost"})
        );
        // Someone else reviewed it first: the message is resolved all the same.
        reply(
            &runtime,
            &replies,
            json!({"id":review["id"],"err":format!("capability error: {TASK_UNKNOWN_OUTCOME_PREFIX}not-found")}),
        );
        settle(cx, &runtime);
        assert!(next(&mut requests).is_none(), "Discard never resends");
        composer.update(cx, |c, cx| {
            assert!(c.cloud.unknown.current.is_none());
            assert!(c.failure.is_none());
            assert_eq!(c.input.read(cx).text(), "Fix the build");
            // New sends work again.
            assert!(c.send_cloud_task("Fix the build".into(), false, cx));
            assert!(c.cloud.pending_native.is_some());
            c.cloud.task = None;
        });
    }

    fn reviewed(review: &Value) -> Value {
        json!({"id":review["id"],"ok":{"accountId":"owner","organizationId":null,
            "data":{"reviewed":true,"interruptedCommandId":"lost",
                "commandId":review["params"]["request"]["commandId"],"durablyAdmitted":true}}})
    }
    fn admitted(submit: &Value) -> Value {
        json!({"id":submit["id"],"ok":{"accountId":"owner","organizationId":null,
            "data":{"commandId":submit["params"]["request"]["commandId"],"durablyAdmitted":true,
                "state":"accepted"}}})
    }
    fn lost_with_files() -> Value {
        let mut rows = unknown_rows();
        rows[0]["attachments"] = json!([{"assetId":"asset_lost_shot_fixture_0001","mimeType":"image/png",
            "originalName":"shot.png","sizeBytes":3,"sha256":"AAAA"}]);
        rows[0]["errorCode"] = json!("delivery-outcome-unknown");
        rows[0]["failureClass"] = json!("runtime_lost");
        rows
    }

    /// REGRESSION (2026-12-05): after a lost turn, a new message was refused
    /// with "Your earlier message didn't go through. Retry or discard it
    /// first." Send now reviews the lost message and sends the new one; the
    /// lost one stays in the chat with its files and its Retry.
    #[gpui::test]
    fn a_new_send_after_a_lost_turn_goes_out(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (composer, state, mut requests, replies) = composer_with_requests(cx);
        composer.update(cx, |c, cx| {
            c.observe_cloud_unknown(&lost_with_files(), cx);
            c.input
                .update(cx, |input, cx| input.set_text("Something new", cx));
            assert!(c.send_cloud_task("Something new".into(), false, cx));
            assert!(c.failure.is_none(), "{:?}", c.failure);
            assert!(
                c.cloud.pending_native.is_some(),
                "the new message is on its way"
            );
            assert_eq!(
                c.input.read(cx).text(),
                "",
                "it left the draft like any Send"
            );
            assert_eq!(c.cloud_activity(), Some("Sending message…"));
        });
        settle(cx, &runtime);
        let review = next(&mut requests).expect("the lost message is reviewed first");
        assert_eq!(
            review["params"]["request"]["action"],
            json!({"type":"review-unknown","interruptedCommandId":"lost"})
        );
        assert!(
            next(&mut requests).is_none(),
            "the new run waits for the review"
        );
        reply(&runtime, &replies, reviewed(&review));
        settle(cx, &runtime);
        let submit = next(&mut requests).expect("then the new message is sent");
        let action = &submit["params"]["request"]["action"];
        assert_eq!(action["type"], "submit");
        assert_eq!(action["payload"]["request"]["prompt"], "Something new");
        reply(&runtime, &replies, admitted(&submit));
        settle(cx, &runtime);
        assert!(
            next(&mut requests).is_none(),
            "the lost message is not resent unasked"
        );
        composer.update(cx, |c, cx| {
            assert!(c.cloud.unknown.current.is_none());
            assert!(c.cloud.pending_native.is_none(), "admitted");
            let lost = c.cloud.unknown.superseded.clone().expect("still offered");
            assert_eq!(lost.command, "lost");
            // A history read from before the review can't bring it back as
            // a blocker.
            c.observe_cloud_unknown(&lost_with_files(), cx);
            assert!(c.cloud.unknown.current.is_none());
            assert!(!c.cloud_unknown_blocks_send());
        });
        // The lost bubble stays, with its file.
        let bubble = state
            .read_with(cx, |state, _| {
                state
                    .pending_echoes()
                    .iter()
                    .find(|echo| echo.id == "lost-message")
                    .cloned()
            })
            .expect("the lost message stays in the chat");
        let zuse_model::MessagePart::Text { text, .. } = &bubble.parts[0] else {
            panic!("text bubble");
        };
        assert!(text.starts_with("Fix the build"), "{text}");
        assert!(text.contains("cloud-asset://"), "its file shows: {text}");
        assert!(text.contains("shot.png"), "{text}");
    }

    /// After a newer message went past it, the lost message's Retry still
    /// sends it again, files included, with no second review.
    #[gpui::test]
    fn retry_still_works_after_a_newer_message_went_past(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (composer, _state, mut requests, replies) = composer_with_requests(cx);
        composer.update(cx, |c, cx| {
            c.observe_cloud_unknown(&lost_with_files(), cx);
            assert!(c.send_cloud_task("Something new".into(), false, cx));
        });
        settle(cx, &runtime);
        let review = next(&mut requests).expect("review");
        reply(&runtime, &replies, reviewed(&review));
        settle(cx, &runtime);
        let submit = next(&mut requests).expect("new message");
        reply(&runtime, &replies, admitted(&submit));
        settle(cx, &runtime);
        composer.update(cx, |c, cx| {
            assert!(c.cloud.unknown.superseded.is_some());
            c.retry_cloud_superseded(cx);
            assert!(c.cloud.unknown.superseded.is_none());
        });
        settle(cx, &runtime);
        let resend = next(&mut requests).expect("the lost message is sent again");
        let action = &resend["params"]["request"]["action"];
        assert_eq!(
            action["type"], "submit",
            "already reviewed: no review first"
        );
        assert_eq!(action["payload"]["request"]["prompt"], "Fix the build");
        assert_eq!(
            action["attachments"][0]["assetId"],
            "asset_lost_shot_fixture_0001"
        );
        assert_ne!(action["messageId"], "lost-message");
        composer.update(cx, |c, _| c.cloud.task = None);
    }

    /// A lost message's bubble shows its files, not only its text.
    #[gpui::test]
    fn a_lost_message_shows_its_files(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (composer, state, _requests, _replies) = composer_with_requests(cx);
        composer.update(cx, |c, cx| {
            // The echo shown when it was sent carried only its text.
            c.push_cloud_echo("session", "lost-message", "Fix the build", cx);
            c.observe_cloud_unknown(&lost_with_files(), cx);
        });
        let echoes = state.read_with(cx, |state, _| state.pending_echoes().to_vec());
        assert_eq!(echoes.len(), 1, "the same bubble, not a second one");
        let zuse_model::MessagePart::Text { text, .. } = &echoes[0].parts[0] else {
            panic!("text bubble");
        };
        assert!(text.contains("cloud-asset://"), "{text}");
    }

    #[gpui::test]
    fn a_message_that_already_has_a_reply_is_never_resent(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (composer, state, mut requests, _replies) = composer_with_requests(cx);
        state.update(cx, |state, _| {
            state.apply_transcript(
                serde_json::from_value(json!([
                    {"id":"lost-message","role":"user","parts":[{"kind":"text","id":"t","text":"Fix the build"}],"createdAt":1,"deviceId":"runtime"},
                    {"id":"reply","role":"assistant","parts":[{"kind":"text","id":"r","text":"Fixed it."}],"createdAt":2,"deviceId":"runtime"}
                ]))
                .unwrap(),
            )
        });
        composer.update(cx, |c, cx| {
            c.observe_cloud_unknown(&unknown_rows(), cx);
            c.retry_cloud_unknown(cx);
            assert!(
                c.cloud.pending_native.is_none(),
                "it may have run: no resend"
            );
            c.discard_cloud_unknown(cx);
            assert_eq!(
                c.input.read(cx).text(),
                "",
                "a message that ran isn't restored"
            );
        });
        settle(cx, &runtime);
        let review = next(&mut requests).expect("Dismiss still reviews it");
        assert_eq!(
            review["params"]["request"]["action"]["type"],
            "review-unknown"
        );
        assert!(next(&mut requests).is_none());
        composer.update(cx, |c, _| c.cloud.unknown.review = None);
    }

    /// Discard puts the lost message's annotation back on the draft. When the
    /// server doesn't confirm it, the message keeps its own copy instead.
    #[gpui::test]
    fn a_discarded_message_restages_its_annotation_once(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (composer, _state, mut requests, replies) = composer_with_requests(cx);
        let note = crate::context_items::chat_annotation("session", "Quoted", "Fix this part");
        let mut rows = unknown_rows();
        rows[0]["text"] = json!(crate::context_items::with_contexts(
            "Fix the build",
            &[note.clone()]
        ));
        for confirmed in [false, true] {
            composer.update(cx, |c, cx| {
                c.observe_cloud_unknown(&rows, cx);
                c.discard_cloud_unknown(cx);
                assert_eq!(c.input.read(cx).text(), "Fix the build");
                assert_eq!(c.staged_contexts(cx).len(), 1);
            });
            settle(cx, &runtime);
            let review = next(&mut requests).expect("review request sent");
            let error = if confirmed {
                format!("capability error: {TASK_UNKNOWN_OUTCOME_PREFIX}not-found")
            } else {
                "The server is busy.".into()
            };
            reply(&runtime, &replies, json!({"id":review["id"],"err":error}));
            settle(cx, &runtime);
            composer.update(cx, |c, cx| {
                let staged = c.staged_contexts(cx);
                assert_eq!(c.cloud.unknown.current.is_none(), confirmed);
                assert_eq!(staged.len(), usize::from(confirmed));
                if confirmed {
                    assert_eq!(staged[0].body, note.body);
                } else {
                    assert_eq!(c.input.read(cx).text(), "");
                }
            });
        }
    }

    /// A cloud turn that is running (as the server's command record says)
    /// puts Stop on the empty composer, and Stop sends the interrupt to the
    /// chat's computer.
    #[gpui::test]
    fn stop_on_a_running_cloud_turn_sends_the_interrupt(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (composer, _state, mut requests, _replies) = composer_with_requests(cx);
        let turn = |state: &str| {
            json!([{"commandId":"turn","messageId":"turn-message","text":"Fix the build",
                "executionState":state,"createdAt":1}])
        };
        composer.update(cx, |c, cx| {
            assert_eq!(c.button_mode(cx), crate::composer::SendButtonMode::Send);
            c.apply_cloud_admissions(&turn("running"), cx);
            assert_eq!(c.button_mode(cx), crate::composer::SendButtonMode::Stop);
            c.interrupt_selected(cx);
            assert_eq!(c.cloud_activity(), Some("Stopping agent…"));
        });
        settle(cx, &runtime);
        let stop = next(&mut requests).expect("interrupt sent");
        assert_eq!(stop["method"], methods::CLOUD_TASK_COMMAND);
        assert_eq!(stop["params"]["workspaceId"], "task");
        assert_eq!(stop["params"]["request"]["sessionId"], "session");
        assert_eq!(
            stop["params"]["request"]["action"]["payload"],
            json!({"kind":"interrupt"})
        );
        composer.update(cx, |c, cx| {
            c.apply_cloud_admissions(&turn("cancelled"), cx);
            assert!(!c.run_live(cx), "the turn ended: no Stop");
        });
    }
}
