//! Intern avatars in the shell: the shared renderer, and choosing a picture
//! of your own for an Intern's settings page.
use super::*;
use zuse_protocol::interns::Intern;
use zuse_protocol::presentation::intern_mascots::Mood;
pub(super) use zuse_viewport::intern_avatar::InternFace;

/// An Intern's profile picture, `size` logical pixels across.
#[track_caller]
pub(super) fn intern_mascot(face: &InternFace, size: f32) -> gpui::Div {
    zuse_viewport::intern_avatar::intern_face(face, size)
}

/// What a saved Intern looks like: its picture, else its robot.
pub(super) fn intern_avatar(intern: &Intern) -> InternFace {
    InternFace::of(intern)
}

impl Shell {
    /// Ask for a picture, then crop and shrink it off the main thread. The
    /// result lands on the open settings page; saving the page stores it with
    /// the Intern on its home device, which every client reads it from.
    pub(super) fn upload_intern_picture(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use image".into()),
        });
        cx.spawn(async move |this, cx| {
            let Some(path) = paths
                .await
                .ok()
                .and_then(Result::ok)
                .flatten()
                .and_then(|paths| paths.into_iter().next())
            else {
                return;
            };
            let prepared = cx
                .background_executor()
                .spawn(async move {
                    let bytes =
                        std::fs::read(&path).map_err(|_| "Zuse couldn't open that file.")?;
                    zuse_viewport::intern_avatar::prepare_image(&bytes)
                })
                .await;
            let _ = this.update(cx, |this, cx| match prepared {
                Ok(url) => {
                    if let Some(form) = this.intern_ui.page.as_mut() {
                        form.image = Some(url);
                    }
                    cx.notify();
                }
                Err(text) => this.show_notice(crate::toast::ToastKind::Error, text, cx),
            });
        })
        .detach();
    }
}

impl Shell {
    /// Open an Intern's settings page in the isolated native fixture.
    #[doc(hidden)]
    pub fn fixture_open_intern_editor(&mut self, intern_id: &str, cx: &mut Context<Self>) {
        let intern = self
            .state
            .read(cx)
            .interns
            .iter()
            .find(|intern| intern.id == intern_id)
            .cloned();
        if let Some(intern) = intern {
            self.open_intern_editor(intern, cx);
        }
    }
}

impl Shell {
    /// An Intern's face as the shell shows it, with its mood: what the
    /// coordinator and its threads are doing right now.
    pub(super) fn intern_face(&self, intern: &Intern, cx: &App) -> InternFace {
        intern_face_in(self.state.read(cx), intern)
    }
}

/// [`Shell::intern_face`] for an Intern on the computer whose state is `state`.
pub(crate) fn intern_face_in(state: &AppState, intern: &Intern) -> InternFace {
    let now = chrono::Utc::now();
    let status = |chat: &str| {
        state
            .chats
            .iter()
            .find(|c| c.id == chat)
            .map(|row| state.display_status_for(row, now))
    };
    let workers: Vec<_> = intern
        .workers
        .iter()
        .filter_map(|w| status(&w.chat_id))
        .collect();
    // A new Intern about to speak (its computer still starting included)
    // works, as its chat's thinking line says, and a computer still coming
    // up is not offline: starting is never a state of its own.
    let coordinator = match status(&intern.coordinator_chat_id) {
        Some(
            status @ (zuse_protocol::ChatIndicator::AwaitingInput
            | zuse_protocol::ChatIndicator::Errored),
        ) => Some(status),
        status => {
            let thinking = matches!(
                crate::turn_activity::TurnActivity::local(state, &intern.coordinator_chat_id, now)
                    .line,
                crate::turn_activity::Line::Working { .. }
                    | crate::turn_activity::Line::Sending { .. }
            );
            if thinking {
                Some(zuse_protocol::ChatIndicator::Working)
            } else {
                status
            }
        }
    };
    InternFace::of(intern).with_mood(mood_of(
        intern,
        state.device_online(&intern.config.home_device_id, now) || state.computer_starting(),
        coordinator,
        &workers,
    ))
}

/// What an Intern's mascot should show, from the same state the rest of the
/// shell reads. Chat statuses arrive already staleness-gated, so a session
/// nobody refreshed never reads as working. In order:
///
/// 1. Not active (paused, stopped, archived): resting.
/// 2. Its home device offline: offline, whatever its chats last said.
/// 3. An open decision, an issue waiting on you, or any of its chats
///    waiting for input: needs you.
/// 4. Its own last turn failed and nobody has looked: blocked.
/// 5. Its own turn running: working. Thinking and tool use look the same,
///    because the session status doesn't tell them apart.
/// 6. Only its threads running: delegating.
/// 7. Its own turn finished and not seen yet: done.
/// 8. Otherwise, including a coordinator chat not synced yet: awake.
///
/// A message just sent already reads as working (see
/// `AppState::display_status_for`), so the mascot greets it with the hop
/// that starts work. There is no separate loading mood on purpose: a new
/// Intern before its first reply reads as working (its chat shows the
/// thinking line), and a thread's "Starting" label only means no data has
/// arrived yet, which a stuck thread looks the same as.
pub(super) fn mood_of(
    intern: &Intern,
    home_online: bool,
    coordinator: Option<zuse_protocol::ChatIndicator>,
    workers: &[zuse_protocol::ChatIndicator],
) -> Mood {
    use zuse_protocol::ChatIndicator as C;
    use zuse_protocol::interns::{InternIssueStatus, InternStatus};
    if intern.status != InternStatus::Active {
        return Mood::Resting;
    }
    if !home_online {
        return Mood::Offline;
    }
    let asks = intern.decisions.iter().any(|d| d.answer.is_none())
        || intern
            .issues
            .iter()
            .any(|i| i.details.status == InternIssueStatus::NeedsYou)
        || coordinator == Some(C::AwaitingInput)
        || workers.contains(&C::AwaitingInput);
    if asks {
        Mood::NeedsYou
    } else if coordinator == Some(C::Errored) {
        Mood::Blocked
    } else if coordinator == Some(C::Working) {
        Mood::Working
    } else if workers.contains(&C::Working) {
        Mood::Delegating
    } else if coordinator == Some(C::Completed) {
        Mood::Done
    } else {
        Mood::Awake
    }
}
