//! A prompt link's message in the new-chat draft. It is put there for the
//! person to read and send; nothing here sends.
use super::*;

/// Whether the message box shows some web address in `text` without its end
/// (a query, a fragment, a cut label), so reading the draft isn't enough.
pub(crate) fn shortens_addresses(text: &str) -> bool {
    web_links(text, None, &[])
        .iter()
        .any(|link| link.path.contains(['?', '#', '@']) || link.basename.ends_with('…'))
}

impl Composer {
    /// The text a prompt link would carry, and whether the draft also holds
    /// something a link can't.
    pub(crate) fn linkable_draft(&self, cx: &App) -> Option<(String, bool)> {
        let text = self.input.read(cx).text();
        let more = !self.staged().is_empty()
            || !self.staged_appshots().is_empty()
            || self.staged_note_count(cx) > 0;
        (!text.trim().is_empty()).then(|| (text.to_owned(), more))
    }

    /// Put a link's prompt after what the draft in front holds, or in place
    /// of its text, which Up still brings back.
    pub(crate) fn place_linked_prompt(
        &mut self,
        prompt: String,
        replace: bool,
        cx: &mut Context<Self>,
    ) {
        let text = self.input.read(cx).text().to_owned();
        if replace && !text.is_empty() {
            self.keep_cleared(text);
            self.input.update(cx, |input, cx| input.set_text("", cx));
            self.reconcile_attachment_mentions(cx);
        }
        let prompt = draft_store::CarriedDraft::restored(prompt, Vec::new(), Vec::new());
        self.receive_carried_draft(prompt, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_the_box_cuts_needs_a_look() {
        for whole in [
            "Fix https://github.com/acme/web/issues/3 please",
            "No address, just what? #1 @me",
            "Read [the docs](https://example.com/docs?secret=1)",
            "`https://example.com/?q=1`",
        ] {
            assert!(!shortens_addresses(whole), "{whole}");
        }
        let long = format!("https://example.com/{}", "a".repeat(80));
        for cut in [
            "Read https://example.com/docs?then=delete-everything",
            "Read https://example.com/docs#then-delete",
            long.as_str(),
        ] {
            assert!(shortens_addresses(cut), "{cut}");
        }
    }

    #[gpui::test]
    fn a_linked_prompt_never_loses_the_draft(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| AppState::new());
        let composer = cx.new(|cx| Composer::new(state, cx));
        composer.update(cx, |composer, cx| {
            composer.seed_draft("Mine".into(), cx);
            composer.place_linked_prompt("Linked".into(), false, cx);
            assert_eq!(composer.input.read(cx).text(), "Mine\nLinked");
            composer.place_linked_prompt("Second".into(), true, cx);
            assert_eq!(composer.input.read(cx).text(), "Second");
            assert_eq!(composer.cleared_drafts.last().unwrap().text, "Mine\nLinked");
        });
    }
}
