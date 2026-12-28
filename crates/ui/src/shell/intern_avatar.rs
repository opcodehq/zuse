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

/// An Intern's face with its mood: what it and its threads are doing right
/// now. `home` is the state of the computer it runs on, and `account` the
/// state that lists it, whose account knows a cloud Intern's turns even while
/// nothing here is connected to its computer.
pub(super) fn intern_face_in(
    home: &AppState,
    account: &AppState,
    intern: &Intern,
    cx: &App,
) -> InternFace {
    use zuse_protocol::ChatIndicator as C;
    let now = chrono::Utc::now();
    let status = |chat: &str| {
        home.chats
            .iter()
            .find(|c| c.id == chat)
            .map(|row| home.display_status_for(row, now))
    };
    let (listed, listed_threads) = account.cloud_intern_turns(intern, cx);
    let workers: Vec<_> = intern
        .workers
        .iter()
        .filter_map(|w| status(&w.chat_id))
        .chain(listed_threads)
        .collect();
    // A new Intern about to speak (its computer still starting included)
    // works, as its chat's thinking line says, and a computer still coming
    // up is not offline: starting is never a state of its own.
    let coordinator = match status(&intern.coordinator_chat_id) {
        Some(live @ (C::Working | C::AwaitingInput)) => Some(live),
        _ if listed.is_some() => listed,
        Some(C::Errored) => Some(C::Errored),
        status => {
            let thinking = matches!(
                crate::turn_activity::TurnActivity::local(home, &intern.coordinator_chat_id, now)
                    .line,
                crate::turn_activity::Line::Working { .. }
                    | crate::turn_activity::Line::Sending { .. }
            );
            if thinking { Some(C::Working) } else { status }
        }
    };
    let online = home.device_online(&intern.config.home_device_id, now)
        || home.computer_starting()
        || listed.is_some();
    InternFace::of(intern).with_mood(mood_of(intern, online, coordinator, &workers))
}

/// The line under an Intern's name in the sidebar: its status when it isn't
/// active, then what waits for the person, then what it is doing. A sleeping
/// Intern has none, so a line always means something is going on.
pub(super) fn row_news(intern: &Intern, needs: usize, mood: Mood) -> Option<SharedString> {
    use zuse_protocol::interns::InternStatus;
    if intern.status != InternStatus::Active {
        return Some(format!("{:?}", intern.status).into());
    }
    match mood {
        _ if needs > 0 => Some(waiting_label(needs)),
        Mood::Resting | Mood::Awake => None,
        _ => Some(mood.label().into()),
    }
}

/// How many things wait for the person, in words.
pub(super) fn waiting_label(needs: usize) -> SharedString {
    match needs {
        1 => "1 thing waiting for you".into(),
        _ => format!("{needs} things waiting for you").into(),
    }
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
/// 8. Otherwise nothing runs, or nothing is known to: asleep, like a paused
///    one, so a list tells at a glance who is working.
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
        Mood::Resting
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;
    use zuse_protocol::ChatIndicator as C;

    fn intern(status: &str) -> Intern {
        serde_json::from_value(serde_json::json!({
            "id": "seo", "revision": 1,
            "config": {"name": "SEO", "purpose": "", "homeDeviceId": "", "workerDeviceId": "",
                "repositories": [], "coordinatorModel": {"harness": "codex", "model": null},
                "maxConcurrentWorkers": 4, "maxFollowups": 3},
            "status": status, "coordinatorChatId": "intern-seo-0",
            "previousCoordinatorChats": [], "decisions": [], "issues": [],
            "workers": [{"chatId": "worker-1", "deviceId": "", "spaceId": "",
                "objective": "Audit titles", "followups": 0}]
        }))
        .unwrap()
    }

    #[test]
    fn an_intern_sleeps_unless_something_is_going_on_and_then_its_row_says_what() {
        let active = intern("active");
        for (coordinator, workers, mood, news) in [
            (None, vec![], Mood::Resting, None),
            (Some(C::Idle), vec![C::Idle], Mood::Resting, None),
            (Some(C::Working), vec![], Mood::Working, Some("Working")),
            (
                Some(C::Idle),
                vec![C::Working],
                Mood::Delegating,
                Some("Threads working"),
            ),
            (
                Some(C::AwaitingInput),
                vec![],
                Mood::NeedsYou,
                Some("Needs you"),
            ),
            (
                Some(C::Errored),
                vec![],
                Mood::Blocked,
                Some("Needs attention"),
            ),
            (Some(C::Completed), vec![], Mood::Done, Some("Done")),
        ] {
            let shown = mood_of(&active, true, coordinator, &workers);
            assert_eq!(shown, mood, "{coordinator:?} {workers:?}");
            assert_eq!(row_news(&active, 0, shown).as_deref(), news);
        }
        let offline = mood_of(&active, false, Some(C::Working), &[]);
        assert_eq!(row_news(&active, 0, offline).as_deref(), Some("Offline"));
        let waiting = row_news(&active, 2, Mood::NeedsYou);
        assert_eq!(waiting.as_deref(), Some("2 things waiting for you"));
        // A paused one sleeps too; its row says why.
        let paused = intern("paused");
        let mood = mood_of(&paused, true, None, &[]);
        assert_eq!(mood, Mood::Resting);
        assert_eq!(row_news(&paused, 1, mood).as_deref(), Some("Paused"));
    }

    /// Nothing here is connected to its computers: the account's list alone
    /// wakes it, for its own turn and for a thread's.
    #[gpui::test]
    fn a_cloud_intern_working_out_of_sight_is_not_asleep(cx: &mut gpui::TestAppContext) {
        let z = intern("active");
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.apply_cloud_account(serde_json::json!({"user":{"id":"owner"},"orgId":null}));
            state
                .cloud_intern_workspaces
                .insert(z.id.clone(), "home".into());
            state.interns = vec![z.clone()];
            state
        });
        for (own, thread, mood) in [
            (None, None, Mood::Resting),
            (Some("running"), None, Mood::Working),
            (Some("waiting-input"), None, Mood::NeedsYou),
            (None, Some("running"), Mood::Delegating),
            (Some("running"), Some("running"), Mood::Working),
            (None, None, Mood::Resting),
        ] {
            let row = |id: &str, turn: Option<&str>| {
                let mut row = serde_json::json!({"workspaceId":id,"projectId":"p","state":"ready",
                    "desiredState":"ready","createdAt":1,"updatedAt":2});
                if let Some(turn) = turn {
                    row["turn"] = turn.into();
                }
                row
            };
            let mut worker = row("w1", thread);
            worker["computerPurpose"] = "zapper-thread".into();
            worker["zapperThread"] = serde_json::json!({"zapperId":"seo",
                "coordinatorChatId":"intern-seo-0","workerChatId":"worker-1","name":"Audit titles"});
            // Somebody else's busy computer never wakes this Intern.
            let other = row("other", Some("running"));
            state.update(cx, |state, cx| {
                assert!(state.apply_cloud_sidebar_catalog(
                    &serde_json::json!({"accountId":"owner","organizationId":null,
                        "ownerId":"owner","projects":[]}),
                    &serde_json::json!({"accountId":"owner","organizationId":null,
                        "workspaces":[row("home", own), worker, other]}),
                    cx,
                ));
            });
            state.read_with(cx, |state, cx| {
                let face = intern_face_in(state, state, &z, cx);
                assert_eq!(face.mood, mood, "{own:?} {thread:?}");
            });
        }
    }
}
