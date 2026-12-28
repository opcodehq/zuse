//! When a phone hears of a new picture, and whether it may buzz.
use serde::{Deserialize, Serialize};
use zuse_protocol::phone_progress::{Picture, Progress, ProgressChat, ProgressState};

/// An unchanged picture is sent again after this long, before phones call it
/// stale (`zuse_protocol::phone_progress::STALE_MS`).
pub(super) const REFRESH_MS: i64 = 8 * 60_000;
/// A result older than this never buzzes: the phone was out of reach, or the
/// chat only came back into view.
const FRESH_MS: i64 = 2 * 60_000;

/// What a phone was last told.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Shown {
    /// `None` for a phone that was never told anything.
    chats: Option<Vec<(String, ProgressState, i64)>>,
    working: usize,
    waiting: usize,
    pub(super) at: i64,
}

impl Shown {
    pub(super) fn after(picture: &Picture, now: i64) -> Self {
        let chats = picture.chats.iter();
        Self {
            chats: Some(chats.map(|c| (c.id.clone(), c.state, c.since)).collect()),
            working: picture.working,
            waiting: picture.waiting,
            at: now,
        }
    }

    pub(super) fn live(&self) -> bool {
        self.working + self.waiting > 0
    }

    fn says(&self, chat: &ProgressChat) -> bool {
        self.chats
            .iter()
            .flatten()
            .any(|(id, state, _)| *id == chat.id && *state == chat.state)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Step {
    /// Work began.
    Start,
    Update,
    /// Nothing runs any more.
    End,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Push {
    pub step: Step,
    pub picture: Picture,
    /// The chat this push is about, when it should get the person's attention.
    pub buzz: Option<ProgressChat>,
    /// Whether it says anything new, or only that the picture still holds.
    pub news: bool,
}

impl Push {
    pub(super) fn progress(&self, now: i64) -> Progress {
        Progress {
            picture: self.picture.clone(),
            at: now,
            buzz: self.buzz.as_ref().map(|chat| chat.id.clone()),
        }
    }
}

/// What to tell a phone that was last told `shown`.
pub(super) fn plan(shown: &Shown, picture: Picture, now: i64) -> Option<Push> {
    let step = match (shown.live(), picture.live()) {
        (false, false) => return None,
        (false, true) => Step::Start,
        (true, true) => Step::Update,
        (true, false) => Step::End,
    };
    let after = Shown::after(&picture, shown.at);
    let news = after != *shown;
    if !news && now - shown.at < REFRESH_MS {
        return None;
    }
    let buzz = picture.chats.iter().find(|chat| {
        shown.chats.is_some()
            && !shown.says(chat)
            && match chat.state {
                ProgressState::Waiting => true,
                ProgressState::Done | ProgressState::Failed => now - chat.since < FRESH_MS,
                ProgressState::Working => false,
            }
    });
    Some(Push {
        step,
        buzz: buzz.cloned(),
        picture,
        news,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ProgressState::*;

    const NOW: i64 = 1_800_000_000_000;

    fn chat(id: &str, state: ProgressState, since: i64) -> ProgressChat {
        ProgressChat {
            id: id.into(),
            state,
            since,
            title: None,
            sealed: None,
        }
    }
    fn picture(chats: &[(&str, ProgressState, i64)]) -> Picture {
        Picture::of(chats.iter().map(|(id, s, at)| chat(id, *s, *at)).collect())
    }
    fn told(chats: &[(&str, ProgressState, i64)]) -> Shown {
        Shown::after(&picture(chats), NOW)
    }

    #[test]
    fn a_run_starts_quietly_buzzes_when_it_needs_someone_and_ends() {
        let began = NOW - 1000;
        let start = plan(&told(&[]), picture(&[("a", Working, began)]), NOW).unwrap();
        assert_eq!((start.step, start.buzz), (Step::Start, None));

        let shown = told(&[("a", Working, began)]);
        let waiting = plan(&shown, picture(&[("a", Waiting, NOW)]), NOW).unwrap();
        assert_eq!(waiting.step, Step::Update);
        assert_eq!(waiting.buzz.unwrap().id, "a");

        let done = plan(&shown, picture(&[("a", Done, NOW)]), NOW).unwrap();
        assert_eq!(done.step, Step::End);
        assert_eq!(done.buzz.unwrap().state, Done);
    }

    #[test]
    fn the_same_picture_is_only_repeated_before_it_goes_stale() {
        let shown = told(&[("a", Working, NOW)]);
        let same = || picture(&[("a", Working, NOW)]);
        assert_eq!(plan(&shown, same(), NOW + REFRESH_MS - 1), None);
        let again = plan(&shown, same(), NOW + REFRESH_MS).unwrap();
        assert!(!again.news && again.buzz.is_none());
        assert_eq!(plan(&told(&[]), picture(&[]), NOW + REFRESH_MS), None);
    }

    #[test]
    fn nothing_buzzes_twice_late_or_for_a_phone_that_just_joined() {
        let waiting = [("a", Waiting, NOW), ("b", Working, NOW)];
        let push = plan(&told(&waiting), picture(&[("a", Waiting, NOW)]), NOW).unwrap();
        assert_eq!(push.buzz, None);
        let joined = plan(&Shown::default(), picture(&waiting), NOW).unwrap();
        assert_eq!(joined.buzz, None);
        let late = [("a", Done, NOW - FRESH_MS), ("b", Working, NOW)];
        let push = plan(&told(&[("b", Working, NOW)]), picture(&late), NOW).unwrap();
        assert!(push.news && push.buzz.is_none());
    }

    #[test]
    fn a_lost_computer_ends_without_a_result() {
        let push = plan(&told(&[("a", Working, NOW)]), picture(&[]), NOW).unwrap();
        assert_eq!((push.step, push.buzz), (Step::End, None));
        assert!(push.picture.chats.is_empty());
    }
}
