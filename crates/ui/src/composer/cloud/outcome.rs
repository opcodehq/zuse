//! A message that failed, or that its computer lost part way, once nothing
//! will retry it by itself: one row says why, with Retry and Dismiss. It
//! never blocks another message.
//!
//! What it says comes from the server's record of the message: its fixed
//! class of failure (model at capacity, agent sign-in, a stalled turn), else
//! that it didn't go through. The agent's own error, when the transcript has
//! one, says it instead.
use super::*;
use crate::composer::tray::{TrayPill, TrayTone, tray_text_action};
use zuse_protocol::{
    failure_class::{FailureClass, Wording},
    messages::{MESSAGE_RECORD_VERSION, MessageRecord, MessageState},
    submit::Verb,
};

#[derive(Clone, Debug, PartialEq)]
pub(in crate::composer) struct Outcome {
    pub(in crate::composer) message: String,
    /// Which try of it this is about.
    attempt: String,
    text: String,
    attachments: Value,
    class: Option<FailureClass>,
    /// The computer lost it: it may have done some of its work.
    lost: bool,
    can_retry: Retry,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Retry {
    /// The server says whether it runs this message again.
    Server(bool),
    /// An older server gets a copy, while nothing shows the first one ran.
    Copy,
}

impl Outcome {
    fn wording(&self, retry: bool) -> Wording {
        self.class
            .and_then(FailureClass::wording)
            .unwrap_or(match (self.lost, retry) {
                (true, false) => Wording {
                    title: "Couldn't confirm this message",
                    next: "It may have run. Check its reply.",
                },
                (_, true) => Wording {
                    title: "Message didn't go through",
                    next: "The computer couldn't run it. Retry to send it again.",
                },
                (false, false) => Wording {
                    title: "Message didn't go through",
                    next: "The computer couldn't run it. Send it as a new message.",
                },
            })
    }
}

#[derive(Default)]
pub(in crate::composer) struct State {
    pub(in crate::composer) current: Option<Outcome>,
    /// Retry or Dismiss on its way.
    acting: bool,
    /// Tries retried or dismissed here, by message and attempt: an older read
    /// can't bring them back, and the next failure of the message is news.
    settled: HashSet<(String, String)>,
}

fn class(code: &Value) -> Option<FailureClass> {
    serde_json::from_value(code.clone()).ok()
}
/// The newest message, when it ended badly and nobody acted on it.
fn of_records(records: &Value) -> Option<Outcome> {
    let records: Vec<MessageRecord> = serde_json::from_value(records.clone())
        .inspect_err(|error| tracing::warn!(%error, "message records could not be read"))
        .ok()?;
    let record = records
        .into_iter()
        .max_by_key(|record| record.accepted_at)
        .filter(|record| record.notice_open)?;
    Some(Outcome {
        class: class(&json!(record.outcome_code)),
        lost: record.state == MessageState::Interrupted,
        can_retry: Retry::Server(record.can_retry),
        attempt: record.attempt.to_string(),
        attachments: json!(record.input.attachments),
        text: record.input.text,
        message: record.message_id,
    })
}
/// The same from a server without message records.
fn of_admissions(rows: &Value) -> Option<Outcome> {
    let row = rows
        .as_array()?
        .iter()
        .filter(|row| row["messageId"].as_str().is_some_and(|id| !id.is_empty()))
        .max_by_key(|row| row["createdAt"].as_i64().unwrap_or_default())?;
    let lost = row["executionState"] == "outcome-unknown" && row["unknownReviewed"] != true;
    // One the computer refused is back in the draft, which says why.
    let refused = row["errorCode"]
        .as_str()
        .is_some_and(|code| zuse_engine::cloud::task_commands::refusal_message(code).is_some());
    if !lost && (row["executionState"] != "failed" || refused) {
        return None;
    }
    Some(Outcome {
        message: row["messageId"].as_str()?.to_owned(),
        text: row["text"].as_str()?.to_owned(),
        attachments: row["attachments"].clone(),
        class: class(&row["failureClass"]),
        lost,
        can_retry: Retry::Copy,
        attempt: row["commandId"].as_str().unwrap_or_default().to_owned(),
    })
}

/// `text` with `attachments` (server asset records) as the file references a
/// message bubble shows. Files without a valid record are left out.
fn with_files(text: &str, attachments: &Value) -> String {
    let refs: Vec<String> = attachments
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|asset| {
            let asset = serde_json::from_value(asset.clone()).ok()?;
            zuse_engine::cloud::task_commands::asset_ref(&asset).ok()
        })
        .collect();
    zuse_protocol::message_attachments::with_attachments(text, &refs)
}

impl Composer {
    pub(super) fn observe_cloud_outcome(&mut self, history: &Value, cx: &mut Context<Self>) {
        let version = history["messageRecordVersion"].as_u64().unwrap_or(0);
        let found = if version >= u64::from(MESSAGE_RECORD_VERSION) {
            of_records(&history["messages"])
        } else {
            of_admissions(&history["commandAdmissions"])
        }
        .filter(|found| {
            let attempt = (found.message.clone(), found.attempt.clone());
            !self.cloud.outcome.settled.contains(&attempt)
        });
        if self.cloud.outcome.current != found {
            if let Some(found) = &found {
                self.show_cloud_outcome_files(found, cx);
            }
            self.cloud.outcome.current = found;
            cx.notify();
        }
    }
    /// The message's bubble shows its files. While the computer's live
    /// transcript is connected the bubble is this app's echo, which carried
    /// only the text; the server's record names the files.
    fn show_cloud_outcome_files(&mut self, outcome: &Outcome, cx: &mut Context<Self>) {
        let Some(target) = self.cloud_command_target() else {
            return;
        };
        if outcome.attachments.as_array().is_none_or(Vec::is_empty) {
            return;
        }
        let text = with_files(&outcome.text, &outcome.attachments);
        let id = outcome.message.clone();
        self.state.update(cx, |state, cx| {
            if state.transcript.iter().any(|entry| entry.id == id) {
                // Saved history already shows it from the same record.
                return;
            }
            let created_at = state
                .pending_echoes()
                .iter()
                .find(|echo| echo.id == id)
                .map_or_else(
                    || chrono::Utc::now().timestamp_millis(),
                    |echo| echo.created_at,
                );
            let echo = state.user_echo(&id, format!("text:{id}"), text, created_at);
            state.upsert_echo(&target.initial_session, echo);
            cx.notify();
        });
    }
    fn cloud_outcome_can_retry(&self, outcome: &Outcome, cx: &App) -> bool {
        match outcome.can_retry {
            Retry::Server(can) => can,
            // Once it got a reply it may have run: a copy would run it twice.
            Retry::Copy => !zuse_viewport::cloud_response_started(
                &self.state.read(cx).transcript,
                &outcome.message,
            ),
        }
    }
    #[cfg(all(test, feature = "release-gate"))]
    pub(in crate::composer) fn cloud_outcome_title(&self) -> Option<&'static str> {
        let outcome = self.cloud.outcome.current.as_ref()?;
        Some(outcome.wording(true).title)
    }
    pub(super) fn cloud_outcome_retrying(&self) -> bool {
        self.cloud.outcome.acting
    }
    pub(in crate::composer) fn cloud_outcome_row(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<TrayPill> {
        let outcome = self.cloud.outcome.current.as_ref()?;
        if self.cloud.outcome.acting
            || self.run_live(cx)
            || super::super::tray::latest_transcript_error(&self.state.read(cx).transcript)
                .is_some()
        {
            return None;
        }
        let retry = self.cloud_outcome_can_retry(outcome, cx);
        let Wording { title, next } = outcome.wording(retry);
        let pill = TrayPill::new("cloud-message-outcome", title)
            .subtitle(next)
            .tone(TrayTone::Warning)
            .glyph(crate::icons::ALERT_CIRCLE);
        let pill = if retry {
            pill.action(
                tray_text_action("retry-cloud-message", "Retry", None, theme)
                    .debug_selector(|| "retry-cloud-message".into())
                    .on_click(cx.listener(|this, _, _, cx| this.act_on_outcome(Verb::Retry, cx))),
            )
        } else {
            pill
        };
        Some(
            pill.action(
                tray_text_action("dismiss-cloud-message", "Dismiss", None, theme)
                    .debug_selector(|| "dismiss-cloud-message".into())
                    .on_click(cx.listener(|this, _, _, cx| this.act_on_outcome(Verb::Dismiss, cx))),
            ),
        )
    }
    /// Retry or dismiss the message the row is about.
    pub(in crate::composer) fn act_on_outcome(&mut self, verb: Verb, cx: &mut Context<Self>) {
        let (Some(outcome), Some(target)) = (
            self.cloud.outcome.current.clone(),
            self.cloud_command_target(),
        ) else {
            return;
        };
        if std::mem::replace(&mut self.cloud.outcome.acting, true) {
            return;
        }
        self.failure = None;
        let retry = verb == Verb::Retry;
        let origin = self.origin();
        cx.spawn(async move |this, cx| {
            let chat = target.initial_session.clone();
            let route = Route::Cloud(target);
            let result = route.act(&chat, &outcome.message, verb).await;
            // A server that can't retry a message gets it once more under a
            // new id, which is this device's until the server has it.
            let again = result
                .as_ref()
                .ok()
                .and_then(|reply| reply["messageId"].as_str())
                .filter(|id| retry && *id != outcome.message)
                .map(str::to_owned);
            let _ = this.update(cx, |this, cx| {
                let state = &mut this.cloud.outcome;
                state.acting = false;
                match result {
                    Ok(_) => {
                        state
                            .settled
                            .insert((outcome.message.clone(), outcome.attempt.clone()));
                        state.current = None;
                        if let Some(again) = &again {
                            let text = with_files(&outcome.text, &outcome.attachments);
                            this.state.update(cx, |state, _| {
                                state.remove_admission_message(&chat, &outcome.message)
                            });
                            this.push_cloud_echo(&chat, again, &text, cx);
                        }
                        cx.emit(ComposerEvent::CloudLaunchChanged);
                    }
                    Err(error) => {
                        let action = if retry { "retry" } else { "dismiss" };
                        this.failure =
                            Some(format!("Couldn't {action} the message: {error}").into());
                        this.failure_key = None;
                    }
                }
                cx.notify();
            });
            let Some(again) = again else {
                return;
            };
            Self::follow_copy(&this, &route, &chat, &again, &outcome.text, origin, cx).await;
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_message_speaks_until_someone_acts() {
        let failed = json!([
            {"commandId":"a","messageId":"a","text":"one","executionState":"failed","createdAt":1},
            {"commandId":"b","messageId":"b","text":"two","executionState":"outcome-unknown","createdAt":2}
        ]);
        let outcome = of_admissions(&failed).unwrap();
        assert_eq!((outcome.message.as_str(), outcome.lost), ("b", true));
        // A newer message that runs: nothing to say about the older ones.
        let mut later = failed.clone();
        later.as_array_mut().unwrap().push(
            json!({"commandId":"c","messageId":"c","text":"three","executionState":"running","createdAt":3}),
        );
        assert_eq!(of_admissions(&later), None);
    }
    #[test]
    fn a_record_says_whether_its_notice_is_open() {
        let record = |open: bool| {
            json!([{"messageId":"m","sessionId":"s","state":"interrupted","attempt":3,"revision":4,
                "acceptedAt":1,"noticeOpen":open,"canRetry":true,"input":{"text":"hi"}}])
        };
        let outcome = of_records(&record(true)).unwrap();
        assert!(outcome.lost);
        assert_eq!(outcome.can_retry, Retry::Server(true));
        // While the server retries it by itself, there is nothing to press.
        assert_eq!(of_records(&record(false)), None);
    }

    /// Retry failed too: that is news, and the message can be retried again.
    #[gpui::test]
    fn a_message_that_fails_again_after_retry_says_so(cx: &mut gpui::TestAppContext) {
        let mut chat = super::super::test_chat::Chat::new(cx);
        let failed = |attempt: u32| {
            json!({"messageRecordVersion":1,"messages":[{"messageId":"m","sessionId":"session",
                "state":"failed","attempt":attempt,"revision":attempt,"acceptedAt":1,
                "noticeOpen":true,"canRetry":true,"input":{"text":"hi"}}]})
        };
        let observe =
            |chat: &super::super::test_chat::Chat, attempt, cx: &mut gpui::TestAppContext| {
                chat.composer.update(cx, |c, cx| {
                    c.observe_cloud_outcome(&failed(attempt), cx);
                    c.cloud.outcome.current.is_some()
                })
            };
        assert!(observe(&chat, 1, cx));
        chat.composer
            .update(cx, |c, cx| c.act_on_outcome(Verb::Retry, cx));
        let act = chat.asked(zuse_protocol::methods::ACT_ON_MESSAGE, cx);
        chat.answer(&act, json!({"messageId":"m"}), cx);
        assert!(!observe(&chat, 1, cx), "an older read changes nothing");
        assert!(observe(&chat, 2, cx));
    }
}
