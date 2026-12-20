//! Which messages ease in. A message the agent writes while the chat is on
//! screen arrives with a short fade and rise ([`crate::motion::MESSAGE_IN`]);
//! everything the chat already held when it opened, and older history paged
//! in above, appears still. Scrolling a virtualized row back into view never
//! replays it: the start is kept here, by message, not in the row's element
//! state.
use std::collections::{HashMap, HashSet};
use std::time::Instant;

use gpui::SharedString;

/// How much older than the chat's opening a message may be stamped and
/// still count as arriving live: another computer's clock can run behind.
const CLOCK_SLACK_MS: i64 = 5_000;

#[derive(Default)]
pub(super) struct Entrances {
    /// When this chat opened here (epoch ms), set by the first update.
    opened_ms: Option<i64>,
    known: HashSet<SharedString>,
    started: HashMap<SharedString, Instant>,
}

impl Entrances {
    /// Another chat: nothing it shows has arrived yet.
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    /// Note the chat's messages (id, epoch ms stamp). One first seen now
    /// starts its entrance at `now` when it is stamped after the chat opened,
    /// or when it is the first the chat shows under a thinking line that was
    /// on screen (`thinking`): a new Zapper's first reply, whatever clock
    /// stamped it.
    pub(super) fn observe<'a>(
        &mut self,
        messages: impl IntoIterator<Item = (&'a str, i64)>,
        thinking: bool,
        wall_ms: i64,
        now: Instant,
    ) {
        let opened = *self.opened_ms.get_or_insert(wall_ms);
        let first = thinking && self.known.is_empty();
        for (id, stamped) in messages {
            if self.known.contains(id) {
                continue;
            }
            let id = SharedString::from(id.to_owned());
            self.known.insert(id.clone());
            if first || stamped >= opened - CLOCK_SLACK_MS {
                self.started.insert(id, now);
            }
        }
        let span = crate::motion::MESSAGE_IN.total();
        self.started
            .retain(|_, start| now.saturating_duration_since(*start) < span);
    }

    /// The message's entrance progress in 0..1 while it runs, else `None`.
    pub(super) fn progress(&self, id: &str, now: Instant) -> Option<f32> {
        let start = self.started.get(id)?;
        let spec = crate::motion::MESSAGE_IN;
        let total = spec.total().as_secs_f32();
        let raw = now.saturating_duration_since(*start).as_secs_f32() / total.max(f32::EPSILON);
        (raw < 1.0).then(|| spec.progress(raw))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// What the chat held when it opened stays still; the agent's first
    /// message after that eases in once, and is still once it has landed.
    #[test]
    fn only_messages_arriving_after_the_chat_opened_ease_in() {
        let now = Instant::now();
        let mut entrances = Entrances::default();
        entrances.observe([("old", 1_000), ("older", 500)], false, 60_000, now);
        assert_eq!(entrances.progress("old", now), None, "history is still");

        entrances.observe([("old", 1_000), ("hello", 61_000)], true, 61_000, now);
        assert_eq!(entrances.progress("hello", now), Some(0.0));
        let later = now + crate::motion::MESSAGE_IN.total() / 2;
        assert!(
            entrances
                .progress("hello", later)
                .is_some_and(|t| t > 0.0 && t < 1.0)
        );
        let landed = now + crate::motion::MESSAGE_IN.total() + Duration::from_millis(1);
        assert_eq!(entrances.progress("hello", landed), None);

        // Seen again (a row scrolled back into view): never replays.
        entrances.observe([("hello", 61_000)], true, 62_000, landed);
        assert_eq!(entrances.progress("hello", landed), None);
    }

    /// A computer whose clock runs a little behind still gets the entrance;
    /// older history paged in later does not, even under a thinking line.
    #[test]
    fn clock_skew_counts_but_paged_history_does_not() {
        let now = Instant::now();
        let mut entrances = Entrances::default();
        entrances.observe(std::iter::empty(), false, 60_000, now);
        entrances.observe([("skewed", 57_000)], false, 70_000, now);
        entrances.observe([("paged", 10_000)], true, 70_000, now);
        assert!(entrances.progress("skewed", now).is_some());
        assert_eq!(entrances.progress("paged", now), None);
    }

    /// A new Zapper's first reply under its thinking line eases in even
    /// when its computer stamped it with a clock far behind; without a
    /// thinking line on screen, an old stamp is history.
    #[test]
    fn a_first_reply_under_the_thinking_line_eases_in_whatever_its_stamp() {
        let now = Instant::now();
        let mut entrances = Entrances::default();
        entrances.observe(std::iter::empty(), true, 60_000, now);
        entrances.observe([("hello", 1_000)], true, 61_000, now);
        assert!(entrances.progress("hello", now).is_some());

        let mut opened = Entrances::default();
        opened.observe(std::iter::empty(), false, 60_000, now);
        opened.observe([("hello", 1_000)], false, 61_000, now);
        assert_eq!(opened.progress("hello", now), None);
    }
}
