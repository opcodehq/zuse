//! Composer keyboard state that outlives a single keystroke: browsing the
//! chat's sent messages with Up/Down, and the two-press Escape that stops a
//! running agent.

use std::time::{Duration, Instant};

/// How long the second Escape may trail the first and still stop the agent.
pub(crate) const DOUBLE_ESCAPE_WINDOW: Duration = Duration::from_millis(500);
/// How long "press Esc again to clear" stays armed on an idle draft.
pub(crate) const CLEAR_CONFIRM_WINDOW: Duration = Duration::from_millis(1500);

/// One cursor over the chat's sent messages. The list is captured when
/// browsing starts and stays fixed until the user edits, sends or navigates.
#[derive(Debug, Default)]
pub(crate) struct MessageRecall {
    /// Position in `entries` (newest first); `None` while showing the draft.
    index: Option<usize>,
    /// The unsent draft, restored after stepping past the newest message.
    draft: String,
    entries: Vec<String>,
    /// The text recall last put in the editor. Any other text is an edit.
    shown: Option<String>,
}

impl MessageRecall {
    pub(crate) fn browsing(&self) -> bool {
        self.index.is_some()
    }

    /// The draft to keep for this chat if the user leaves mid-browse.
    pub(crate) fn unsent_draft(&self) -> Option<&str> {
        self.browsing().then_some(self.draft.as_str())
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    /// An edit to a recalled message makes it the new draft.
    pub(crate) fn observe_text(&mut self, text: &str) {
        if self.shown.as_deref().is_some_and(|shown| shown != text) {
            self.reset();
        }
    }

    /// Step `-1` (older) or `1` (newer). `messages` are oldest first and are
    /// only read when browsing starts. Returns the text to show, or `None`
    /// when there is nothing further in that direction.
    pub(crate) fn navigate(
        &mut self,
        direction: isize,
        current: &str,
        messages: impl FnOnce() -> Vec<String>,
    ) -> Option<String> {
        if self.index.is_none() {
            if direction > 0 {
                return None;
            }
            let mut entries = messages();
            if entries.is_empty() {
                return None;
            }
            entries.reverse();
            self.entries = entries;
            self.draft = current.to_owned();
        }
        let position = self.index.map_or(-1, |index| index as isize) - direction;
        if position >= self.entries.len() as isize {
            return None;
        }
        let text = if position < 0 {
            self.index = None;
            std::mem::take(&mut self.draft)
        } else {
            self.index = Some(position as usize);
            self.entries[position as usize].clone()
        };
        self.shown = Some(text.clone());
        Some(text)
    }
}

/// Two deliberate Escape presses on the same draft revision. A held key
/// repeats without a release in between, so it never counts twice.
#[derive(Debug, Default)]
pub(crate) struct DoubleEscape {
    first: Option<(Instant, u64)>,
    released: bool,
}

impl DoubleEscape {
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn release(&mut self) {
        self.released = self.first.is_some();
    }

    /// Record a press. True when it completes a double press.
    pub(crate) fn press(&mut self, revision: u64, now: Instant) -> bool {
        self.press_within(revision, now, DOUBLE_ESCAPE_WINDOW)
    }

    pub(crate) fn press_within(&mut self, revision: u64, now: Instant, window: Duration) -> bool {
        let completes = self.released
            && self.first.is_some_and(|(at, first_revision)| {
                first_revision == revision
                    && now
                        .checked_duration_since(at)
                        .is_some_and(|elapsed| elapsed <= window)
            });
        if completes {
            self.reset();
            return true;
        }
        self.first = Some((now, revision));
        self.released = false;
        false
    }
}
