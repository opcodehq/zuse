//! A local chat handed off elsewhere continues there: its composer stays in
//! place, disabled, and says where the chat went.
use super::Composer;
use gpui::{App, Context, SharedString};

impl Composer {
    /// The placeholder of the chat in front when it moved away, naming
    /// where it went; `None` when it takes messages here.
    pub(crate) fn moved_away(&self, cx: &App) -> Option<SharedString> {
        let state = self.state.read(cx);
        let chat = state.selected_chat.as_deref()?;
        let entry = state.chat_moved(chat)?;
        Some(
            format!(
                "Moved to {} — continue there or Move back",
                entry.destination_name
            )
            .into(),
        )
    }

    /// Lock the editor while the chat in front moved away, with a
    /// placeholder saying so; put the editor back when it didn't.
    pub(super) fn sync_moved(&mut self, cx: &mut Context<Self>) {
        let moved = self.moved_away(cx);
        match (moved, self.moved_placeholder.is_some()) {
            (Some(placeholder), applied) => {
                let saved = self.input.update(cx, |input, cx| {
                    let saved = input.placeholder.clone();
                    if input.placeholder != placeholder {
                        input.set_placeholder(placeholder, cx);
                    }
                    input.read_only = true;
                    saved
                });
                if !applied {
                    self.moved_placeholder = Some(saved);
                }
            }
            (None, true) => {
                let saved = self.moved_placeholder.take().unwrap_or_default();
                self.input.update(cx, |input, cx| {
                    input.read_only = false;
                    input.set_placeholder(saved, cx);
                });
            }
            (None, false) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::send_plan::Refusal;
    use super::*;
    use gpui::AppContext as _;
    use zuse_protocol::handoff::LocalMove;

    fn moved(returned: Option<&str>) -> LocalMove {
        LocalMove {
            handoff_id: "handoff_a".into(),
            workspace_id: "ws".into(),
            session_id: "s".into(),
            destination_name: "Cloud".into(),
            moved_at: 1,
            expected_account_id: "account".into(),
            expected_organization_id: None,
            returned_chat_id: returned.map(str::to_owned),
            moving: false,
        }
    }

    #[gpui::test]
    fn a_moved_chat_disables_its_composer_until_it_takes_messages_again(
        cx: &mut gpui::TestAppContext,
    ) {
        let state = cx.new(|_| crate::state::AppState::new());
        let composer = cx.new(|cx| Composer::new(state.clone(), cx));
        state.update(cx, |state, _| {
            state.selected_chat = Some("chat-a".into());
            state.chat_moves.insert("chat-a".into(), Some(moved(None)));
            state.chat_moves.insert("chat-b".into(), None);
        });
        composer.update(cx, |c, cx| {
            let original = c.input.read(cx).placeholder.clone();
            c.sync_moved(cx);
            let input = c.input.read(cx);
            assert!(input.read_only);
            assert_eq!(
                input.placeholder.as_ref(),
                "Moved to Cloud — continue there or Move back"
            );
            assert!(matches!(
                c.send_block(cx),
                Some(Some(Refusal::MovedAway(_)))
            ));
            // Rendering again keeps the editor's own placeholder to restore.
            c.sync_moved(cx);

            // Another chat in front takes messages with the editor as it was.
            c.state
                .update(cx, |state, _| state.selected_chat = Some("chat-b".into()));
            c.sync_moved(cx);
            let input = c.input.read(cx);
            assert!(!input.read_only);
            assert_eq!(input.placeholder, original);
            assert!(!matches!(
                c.send_block(cx),
                Some(Some(Refusal::MovedAway(_)))
            ));
        });

        // A chat that moved back continues in a new chat here; this one
        // stays closed.
        state.update(cx, |state, _| {
            state.selected_chat = Some("chat-a".into());
            state
                .chat_moves
                .insert("chat-a".into(), Some(moved(Some("moved-1"))));
        });
        composer.update(cx, |c, cx| {
            c.sync_moved(cx);
            assert!(c.input.read(cx).read_only);
        });
    }
}
