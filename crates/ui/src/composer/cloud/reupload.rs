//! A message whose files went missing from its computer before it ran (a
//! restore or recreate replaced the computer's files) is sent again on its
//! own, once, with its files uploaded again:
//!
//! ```text
//! send ─▶ admitted ─▶ kept (files held here)
//!                       ├─ computer takes it (starting, running, done, in the transcript) ─▶ let go
//!                       ├─ refused "file missing" ─▶ upload files again ─▶ send again (once) ─▶ kept
//!                       └─ refused again, or for another reason ─▶ let go; the chat explains
//! ```
//!
//! Meanwhile the chat shows the message waiting for the agent, never refused.
//! Nothing here survives a restart: after one, the chat explains and the
//! files are attached again by hand.
use super::sending::Sent;
use super::*;

/// How many admitted messages keep their files at once; older ones let go.
const KEPT: usize = 8;

/// Refusal codes meaning a message's files weren't on its computer.
pub(super) fn files_missing(code: &str) -> bool {
    matches!(
        code,
        "cloud_command_upload_missing" | "cloud_command_upload_outside_uploads"
    )
}

/// An admitted message with files, until its computer takes it.
struct Kept {
    sent: Sent,
    /// Already sent again once: another refusal is final.
    resent: bool,
}

#[derive(Default)]
pub(in crate::composer) struct State {
    kept: Vec<Kept>,
    /// Messages already sent again, newest last (bounded).
    resent: std::collections::VecDeque<String>,
}

impl State {
    pub(in crate::composer) fn has_kept(&self) -> bool {
        !self.kept.is_empty()
    }
}

impl Composer {
    /// Keep an admitted message's files until its computer takes it.
    pub(super) fn keep_cloud_files(&mut self, sent: Sent) {
        if sent.take.files().is_empty() {
            return;
        }
        let id = &sent.message.id;
        let state = &mut self.cloud.reupload;
        let resent = state.resent.contains(id);
        state.kept.retain(|kept| kept.sent.message.id != *id);
        state.kept.push(Kept {
            sent: Sent {
                take: sent.take.settled(),
                message: sent.message,
            },
            resent,
        });
        if state.kept.len() > KEPT {
            state.kept.remove(0);
        }
    }
    /// Follow kept messages through their command rows: let one go once its
    /// computer takes it, send it again if its files went missing.
    pub(super) fn observe_cloud_reupload(&mut self, admissions: &Value, cx: &mut Context<Self>) {
        let Some(rows) = admissions.as_array() else {
            return;
        };
        let row = |id: &str| rows.iter().find(|row| row["messageId"] == id);
        let mut again = Vec::new();
        let mut refused = Vec::new();
        self.cloud.reupload.kept.retain(|kept| {
            let Some(row) = row(&kept.sent.message.id) else {
                return true;
            };
            match row["executionState"].as_str() {
                None | Some("queued" | "admitted" | "accepted") => true,
                Some("failed")
                    if !kept.resent && row["errorCode"].as_str().is_some_and(files_missing) =>
                {
                    again.push(kept.sent.clone());
                    false
                }
                // Refused for good: its files stay with the refusal, so
                // Edit can put them back in the draft.
                Some("failed") => {
                    refused.push(kept.sent.clone());
                    false
                }
                _ => false,
            }
        });
        for sent in refused {
            self.keep_refused_files(sent);
        }
        for sent in again {
            // Its admission comes later and finds it marked as resent.
            let id = self.send_cloud_message_again(sent, cx);
            let resent = &mut self.cloud.reupload.resent;
            resent.push_back(id);
            if resent.len() > KEPT * 2 {
                resent.pop_front();
            }
        }
    }
    /// A kept message in the transcript ran: let it go.
    pub(super) fn observe_cloud_reupload_transcript(
        &mut self,
        messages: &[zuse_model::SessionMessageEntry],
    ) {
        self.cloud.reupload.kept.retain(|kept| {
            !messages
                .iter()
                .any(|entry| entry.id == kept.sent.message.id)
        });
    }
    /// A message is on its way again because its files went missing, until
    /// its computer takes it: the chat shows it waiting for the agent rather
    /// than refused.
    pub(super) fn cloud_reupload_in_flight(&self) -> bool {
        let cloud = &self.cloud;
        cloud.reupload.kept.iter().any(|kept| kept.resent)
            || cloud.reupload.resent.iter().any(|id| cloud.sending.has(id))
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_chat::Chat;
    use super::*;
    use zuse_protocol::submit::FileRef;

    /// Answer the computer's upload calls until the message itself goes out;
    /// returns it and how many files were uploaded.
    fn deliver(chat: &mut Chat, cx: &mut gpui::TestAppContext, path: &str) -> (Value, usize) {
        let mut commits = 0;
        for _ in 0..16 {
            let Some(request) = chat.next(cx) else {
                continue;
            };
            match request["method"].as_str() {
                Some(methods::UPLOAD_CHUNK) => {
                    assert_eq!(
                        request["params"]["computer"], true,
                        "straight to the computer"
                    );
                    chat.answer(&request, json!({"ok":true}), cx);
                }
                Some(methods::UPLOAD_COMMIT) => {
                    commits += 1;
                    chat.answer(&request, json!({ "path": path }), cx);
                }
                Some(methods::SUBMIT_MESSAGE) => return (request, commits),
                other => panic!("unexpected request {other:?}"),
            }
        }
        panic!("the message never went out");
    }
    fn history(request: &Value, state: &str, code: Option<&str>) -> Value {
        let id = &request["params"]["id"];
        json!({"commandAdmissions":[{"commandId":id,"messageId":id,
            "text":"Look at this","executionState":state,"errorCode":code,"createdAt":2}]})
    }

    #[gpui::test]
    fn a_message_whose_file_went_missing_uploads_it_again_and_resends_once(
        cx: &mut gpui::TestAppContext,
    ) {
        // A cloud chat whose computer is connected sends one with a file.
        let mut chat = Chat::new(cx);
        chat.composer.update(cx, |c, cx| {
            let engine = c.cloud.native.as_ref().unwrap().target.controller.engine();
            c.state.update(cx, |state, _| {
                state.set_test_engine(engine);
                state.connection = crate::state::ConnectionStatus::Ready;
            });
            let file = StagedAttachment::from_file("shot.png", b"png bytes".to_vec());
            c.drafts.insert_files(&c.current_key, vec![file]);
        });
        chat.send("Look at this", false, cx);
        let (first, uploads) = deliver(&mut chat, cx, "/u/a-shot.png");
        assert_eq!(uploads, 1);
        chat.take(&first, cx);
        chat.composer.update(cx, |c, _| {
            assert_eq!(c.cloud.sending.count(), 0);
            assert_eq!(
                c.cloud.reupload.kept.len(),
                1,
                "its file is kept until the computer takes it"
            );
        });

        // The computer's files were replaced: it refuses the message.
        chat.composer.update(cx, |c, cx| {
            c.apply_cloud_admissions(
                &history(&first, "failed", Some("cloud_command_upload_missing")),
                cx,
            );
            assert_eq!(
                c.cloud_activity(),
                Some("Waiting for agent…"),
                "never shown as refused while it recovers"
            );
            assert!(c.failure.is_none());
        });
        let (again, uploads) = deliver(&mut chat, cx, "/u/b-shot.png");
        assert_eq!(uploads, 1, "the file goes to the computer again");
        let message: Submission = serde_json::from_value(again["params"].clone()).unwrap();
        assert_ne!(json!(message.id), first["params"]["id"]);
        assert_eq!(message.text, "Look at this");
        assert_eq!(message.files, [FileRef::Path("/u/b-shot.png".into())]);
        assert_eq!(
            chat.echoed(cx),
            [(message.id, "Look at this".to_owned())],
            "the same message in the chat, under its new identity"
        );
        chat.take(&again, cx);
        chat.composer.update(cx, |c, cx| {
            assert_eq!(c.cloud_activity(), Some("Waiting for agent…"));
            // Refused again: once is enough; the draft explains instead.
            c.apply_cloud_admissions(
                &history(
                    &again,
                    "failed",
                    Some("cloud_command_upload_outside_uploads"),
                ),
                cx,
            );
            assert!(c.cloud.reupload.kept.is_empty());
            assert!(!c.cloud_reupload_in_flight());
        });
        while let Some(request) = chat.next(cx) {
            // Back in the draft, its file goes up ahead of the next Send.
            assert_ne!(request["method"], methods::SUBMIT_MESSAGE, "never a loop");
        }
    }
}
