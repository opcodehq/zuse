//! What a text field hides while sensitive text is hidden.

use super::ComposerInput;
use gpui::{Bounds, Pixels, Point};
use std::ops::Range;
use zuse_viewport::privacy;

impl ComposerInput {
    /// For a field that takes a secret, such as an API key. All of its text
    /// is sensitive, whatever it looks like.
    pub(crate) fn with_sensitive_text(mut self) -> Self {
        self.sensitive_text = true;
        self
    }

    /// What is sensitive of the text on display. In an empty field that is a
    /// suggested prompt or the placeholder, which is Zuse's own text.
    pub(super) fn sensitive_parts(&self, displayed: &str) -> Vec<Range<usize>> {
        if self.content.is_empty() && self.prompt_suggestion.is_none() {
            Vec::new()
        } else if self.sensitive_text {
            std::iter::once(0..displayed.len()).collect()
        } else {
            privacy::ranges(privacy::find(displayed))
        }
    }

    /// Where the hidden parts are, with the text drawn at `origin`.
    pub(super) fn hidden_rows(&self, origin: Point<Pixels>) -> Vec<Bounds<Pixels>> {
        let parts = self.hidden.iter().cloned();
        let rows = parts.flat_map(|part| self.bounds_for_display_range(part));
        rows.map(|row| row + origin).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, TestAppContext};

    const TEXT: &str = "mail jane@example.com";
    type Change = fn(&mut ComposerInput, &mut Context<ComposerInput>);

    /// What the field hides at first and after each change.
    fn hidden(
        cx: &mut TestAppContext,
        field: fn(&mut Context<ComposerInput>) -> ComposerInput,
        changes: &[Change],
    ) -> Vec<Vec<Range<usize>>> {
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(crate::theme::Theme::dark());
            privacy::set_hidden(true, cx);
        });
        let (field, cx) = cx.add_window_view(|_, cx| field(cx));
        let first: Change = |_, _| ();
        let changes = std::iter::once(&first).chain(changes);
        changes
            .map(|change| {
                field.update(cx, change);
                cx.run_until_parked();
                field.read_with(cx, |field, _| field.hidden.clone())
            })
            .collect()
    }

    #[gpui::test]
    fn a_suggested_prompt_is_covered_and_the_placeholder_is_not(cx: &mut TestAppContext) {
        let hidden = hidden(
            cx,
            |cx| ComposerInput::new(TEXT, cx),
            &[
                |field, cx| field.set_prompt_suggestion(Some(TEXT.into()), cx),
                |field, cx| field.set_text("nothing here", cx),
                |field, cx| field.set_text(TEXT, cx),
            ],
        );
        assert_eq!(hidden, [vec![], vec![5..21], vec![], vec![5..21]]);
    }

    #[gpui::test]
    fn all_of_a_secret_is_covered(cx: &mut TestAppContext) {
        let hidden = hidden(
            cx,
            |cx| ComposerInput::new("Paste your key", cx).with_sensitive_text(),
            &[|field, cx| field.set_text("plain words", cx)],
        );
        assert_eq!(hidden, [vec![], vec![0..11]]);
    }
}
