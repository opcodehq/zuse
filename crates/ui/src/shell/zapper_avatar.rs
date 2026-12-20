//! Zapper avatars in the shell: the shared renderer, and choosing a picture
//! of your own for a Zapper's settings page.
use super::*;
use zuse_protocol::presentation::zapper_mascots::Mood;
use zuse_protocol::zappers::Zapper;
pub(super) use zuse_viewport::zapper_avatar::ZapperFace;

/// A Zapper's profile picture, `size` logical pixels across.
#[track_caller]
pub(super) fn zapper_mascot(face: &ZapperFace, size: f32) -> gpui::Div {
    zuse_viewport::zapper_avatar::zapper_face(face, size)
}

/// What a saved Zapper looks like: its picture, else its robot.
pub(super) fn zapper_avatar(zapper: &Zapper) -> ZapperFace {
    ZapperFace::of(zapper)
}

impl Shell {
    /// Ask for a picture, then crop and shrink it off the main thread. The
    /// result lands on the open settings page; saving the page stores it with
    /// the Zapper on its home device, which every client reads it from.
    pub(super) fn upload_zapper_picture(&mut self, cx: &mut Context<Self>) {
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
                    zuse_viewport::zapper_avatar::prepare_image(&bytes)
                })
                .await;
            let _ = this.update(cx, |this, cx| match prepared {
                Ok(url) => {
                    if let Some(form) = this.zapper_ui.page.as_mut() {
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
    /// Open a Zapper's settings page in the isolated native fixture.
    #[doc(hidden)]
    pub fn fixture_open_zapper_editor(&mut self, zapper_id: &str, cx: &mut Context<Self>) {
        let zapper = self
            .state
            .read(cx)
            .zappers
            .iter()
            .find(|zapper| zapper.id == zapper_id)
            .cloned();
        if let Some(zapper) = zapper {
            self.open_zapper_editor(zapper, cx);
        }
    }
}

impl Shell {
    /// A Zapper's face as the shell shows it, with its mood: what the
    /// coordinator and its threads are doing right now.
    pub(super) fn zapper_face(&self, zapper: &Zapper, cx: &App) -> ZapperFace {
        zapper_face_in(self.state.read(cx), zapper)
    }
}

/// [`Shell::zapper_face`] for a Zapper on the computer whose state is `state`.
pub(super) fn zapper_face_in(state: &AppState, zapper: &Zapper) -> ZapperFace {
    let now = chrono::Utc::now();
    let status = |chat: &str| {
        state
            .chats
            .iter()
            .find(|c| c.id == chat)
            .map(|row| state.display_status_for(row, now))
    };
    let workers: Vec<_> = zapper
        .workers
        .iter()
        .filter_map(|w| status(&w.chat_id))
        .collect();
    // A new Zapper about to speak (its computer still starting included)
    // works, as its chat's thinking line says, and a computer still coming
    // up is not offline: starting is never a state of its own.
    let coordinator = match status(&zapper.coordinator_chat_id) {
        Some(
            status @ (zuse_protocol::ChatIndicator::AwaitingInput
            | zuse_protocol::ChatIndicator::Errored),
        ) => Some(status),
        status => {
            let thinking = matches!(
                crate::turn_activity::TurnActivity::local(state, &zapper.coordinator_chat_id, now)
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
    ZapperFace::of(zapper).with_mood(mood_of(
        zapper,
        state.device_online(&zapper.config.home_device_id, now) || state.computer_starting(),
        coordinator,
        &workers,
    ))
}

/// What a Zapper's mascot should show, from the same state the rest of the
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
/// Zapper before its first reply reads as working (its chat shows the
/// thinking line), and a thread's "Starting" label only means no data has
/// arrived yet, which a stuck thread looks the same as.
pub(super) fn mood_of(
    zapper: &Zapper,
    home_online: bool,
    coordinator: Option<zuse_protocol::ChatIndicator>,
    workers: &[zuse_protocol::ChatIndicator],
) -> Mood {
    use zuse_protocol::ChatIndicator as C;
    use zuse_protocol::zappers::{ZapperIssueStatus, ZapperStatus};
    if zapper.status != ZapperStatus::Active {
        return Mood::Resting;
    }
    if !home_online {
        return Mood::Offline;
    }
    let asks = zapper.decisions.iter().any(|d| d.answer.is_none())
        || zapper
            .issues
            .iter()
            .any(|i| i.details.status == ZapperIssueStatus::NeedsYou)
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
