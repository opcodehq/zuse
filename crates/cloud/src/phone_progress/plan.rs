//! When a phone hears of a new picture, and whether it may buzz.
use serde::{Deserialize, Serialize};
use zuse_protocol::phone_progress::{Picture, Progress, ProgressChat, ProgressState, Run};

/// An unchanged picture is sent again after this long, before phones call it
/// stale (`zuse_protocol::phone_progress::STALE_MS`).
pub(super) const REFRESH_MS: i64 = 8 * 60_000;
/// Lines, files and what an agent is at change all the time: they go along
/// with the next step, or by themselves after this long.
const DETAILS_MS: i64 = 60_000;
/// A result older than this never buzzes: the phone was out of reach, or the
/// chat only came back into view.
const FRESH_MS: i64 = 2 * 60_000;

/// What a phone was last told.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Shown {
    /// `None` for a phone that was never told anything.
    chats: Option<Vec<Told>>,
    working: usize,
    waiting: usize,
    pub(super) at: i64,
}

/// A chat, its state and since when, and its steps done of all.
type Headline<'a> = (&'a str, ProgressState, i64, Option<(u32, u32)>);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Told {
    id: String,
    state: ProgressState,
    since: i64,
    run: Option<Run>,
}

impl Shown {
    pub(super) fn after(picture: &Picture, now: i64) -> Self {
        let chats = picture.chats.iter();
        Self {
            chats: Some(
                chats
                    .map(|chat| Told {
                        id: chat.id.clone(),
                        state: chat.state,
                        since: chat.since,
                        run: chat.run.clone(),
                    })
                    .collect(),
            ),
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
            .any(|told| told.id == chat.id && told.state == chat.state)
    }

    /// Whether `chat` already waited below the rows the phone shows, and only
    /// moved up because another was dealt with.
    fn hid(&self, chat: &ProgressChat) -> bool {
        let told = self.chats.iter().flatten();
        let waiting: Vec<i64> = told
            .filter(|told| told.state == ProgressState::Waiting)
            .map(|told| told.since)
            .collect();
        // Those that wait come with the latest first.
        self.waiting > waiting.len()
            && (waiting.iter().min()).is_none_or(|oldest| chat.since <= *oldest)
    }

    /// What is worth telling at once: states and steps.
    fn headlines(&self) -> Vec<Headline<'_>> {
        let steps = |run: &Run| (run.done, run.steps);
        let told = self.chats.iter().flatten();
        told.map(|chat| {
            (
                chat.id.as_str(),
                chat.state,
                chat.since,
                chat.run.as_ref().map(steps),
            )
        })
        .collect()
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
    /// Whether a chat or a step changed. Otherwise only details did, or it
    /// says that the picture still holds.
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

/// What a phone hears next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Next {
    Push(Push),
    /// Nothing before this time, unless the picture changes.
    At(i64),
    /// Nothing runs, and the phone knows.
    Never,
}

/// What to tell a phone that was last told `shown`.
pub(super) fn plan(shown: &Shown, picture: Picture, now: i64) -> Next {
    let step = match (shown.live(), picture.live()) {
        (false, false) => return Next::Never,
        (false, true) => Step::Start,
        (true, true) => Step::Update,
        (true, false) => Step::End,
    };
    let after = Shown::after(&picture, shown.at);
    let counts = |shown: &Shown| (shown.chats.is_some(), shown.working, shown.waiting);
    let news = counts(&after) != counts(shown) || after.headlines() != shown.headlines();
    if !news {
        let due = shown.at
            + if after == *shown {
                REFRESH_MS
            } else {
                DETAILS_MS
            };
        if now < due {
            return Next::At(due);
        }
    }
    let buzz = picture.chats.iter().find(|chat| {
        shown.chats.is_some()
            && !shown.says(chat)
            && match chat.state {
                ProgressState::Waiting => !shown.hid(chat),
                ProgressState::Done | ProgressState::Failed => now - chat.since < FRESH_MS,
                ProgressState::Working => false,
            }
    });
    Next::Push(Push {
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
            run: None,
            sealed: false,
            texts: Default::default(),
        }
    }
    fn push(shown: &Shown, picture: Picture, now: i64) -> Push {
        match plan(shown, picture, now) {
            Next::Push(push) => push,
            other => panic!("{other:?}"),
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
        let start = push(&told(&[]), picture(&[("a", Working, began)]), NOW);
        assert_eq!((start.step, start.buzz), (Step::Start, None));

        let shown = told(&[("a", Working, began)]);
        let waiting = push(&shown, picture(&[("a", Waiting, NOW)]), NOW);
        assert_eq!(waiting.step, Step::Update);
        assert_eq!(waiting.buzz.unwrap().id, "a");

        let done = push(&shown, picture(&[("a", Done, NOW)]), NOW);
        assert_eq!(done.step, Step::End);
        assert_eq!(done.buzz.unwrap().state, Done);
    }

    #[test]
    fn the_same_picture_is_only_repeated_before_it_goes_stale() {
        let shown = told(&[("a", Working, NOW)]);
        let same = || picture(&[("a", Working, NOW)]);
        assert_eq!(
            plan(&shown, same(), NOW + REFRESH_MS - 1),
            Next::At(NOW + REFRESH_MS)
        );
        let again = push(&shown, same(), NOW + REFRESH_MS);
        assert!(!again.news && again.buzz.is_none());
        assert_eq!(plan(&told(&[]), picture(&[]), NOW), Next::Never);
    }

    #[test]
    fn a_step_is_told_at_once_and_details_only_now_and_then() {
        let at = |done, added| {
            let run = Run {
                steps: 5,
                done,
                added,
                ..Run::default()
            };
            Picture::of(vec![ProgressChat {
                run: Some(run),
                ..chat("a", Working, NOW)
            }])
        };
        let shown = Shown::after(&at(1, 10), NOW);
        let step = push(&shown, at(2, 10), NOW + 1);
        assert!(step.news && step.buzz.is_none());
        let soon = plan(&shown, at(1, 20), NOW + 1);
        assert_eq!(soon, Next::At(NOW + DETAILS_MS));
        assert!(!push(&shown, at(1, 20), NOW + DETAILS_MS).news);
    }

    #[test]
    fn nothing_buzzes_twice_late_or_for_a_phone_that_just_joined() {
        let waiting = [("a", Waiting, NOW), ("b", Working, NOW)];
        let again = push(&told(&waiting), picture(&[("a", Waiting, NOW)]), NOW);
        assert_eq!(again.buzz, None);
        let joined = push(&Shown::default(), picture(&waiting), NOW);
        assert_eq!(joined.buzz, None);
        let late = [("a", Done, NOW - FRESH_MS), ("b", Working, NOW)];
        let old = push(&told(&[("b", Working, NOW)]), picture(&late), NOW);
        assert!(old.news && old.buzz.is_none());
    }

    #[test]
    fn a_chat_that_waited_out_of_sight_does_not_buzz_when_it_comes_into_view() {
        let four = [1, 2, 3, 4].map(|n| (["a", "b", "c", "d"][n - 1], Waiting, NOW + n as i64));
        let shown = told(&four);
        let answered = push(&shown, picture(&four[..3]), NOW + 10);
        assert_eq!(answered.picture.chats[2].id, "a");
        assert_eq!(answered.buzz, None);
        let another = [four[0], four[1], four[2], ("e", Waiting, NOW + 9)];
        assert_eq!(
            push(&shown, picture(&another), NOW + 10).buzz.unwrap().id,
            "e"
        );
    }

    #[test]
    fn a_lost_computer_ends_without_a_result() {
        let end = push(&told(&[("a", Working, NOW)]), picture(&[]), NOW);
        assert_eq!((end.step, end.buzz), (Step::End, None));
        assert!(end.picture.chats.is_empty());
    }
}
