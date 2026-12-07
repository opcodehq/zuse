//! A compact note input above selected chat text, staged through the existing context tray.
use super::*;
use crate::composer::{ComposerInput, ComposerInputEvent};
use gpui::{Anchor, Focusable};

pub(super) struct SelectionAnnotation {
    quote: String,
    position: Point<Pixels>,
    input: Option<Entity<ComposerInput>>,
    _events: Option<Subscription>,
}

impl Transcript {
    pub(super) fn show_selection_annotation(&mut self, cx: &mut Context<Self>) {
        let surface = cx.entity_id().as_u64();
        if crate::markdown::selection::anchor_surface() != surface {
            return;
        }
        let Some(quote) =
            crate::markdown::selection::selected_text().filter(|s| !s.trim().is_empty())
        else {
            return;
        };
        let Some(bounds) = render::selected_bounds(surface) else {
            return;
        };
        self.annotation = Some(SelectionAnnotation {
            quote,
            position: point(bounds.left(), bounds.top() - px(8.0)),
            input: None,
            _events: None,
        });
        cx.notify();
    }

    fn edit_selection_annotation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.annotation.is_none() {
            return;
        }
        crate::markdown::selection::hold(cx.entity_id().as_u64(), true);
        let input = cx.new(|cx| {
            ComposerInput::new("Add a note…", cx)
                .with_text_metrics(12.0, 20.0)
                .with_viewport_height(100.0)
                .without_overflow_fade()
        });
        let events = cx.subscribe(&input, |this, _, event, cx| match event {
            ComposerInputEvent::Submitted | ComposerInputEvent::ModifiedSubmitted => {
                this.submit_selection_annotation(cx)
            }
            ComposerInputEvent::Edited => cx.notify(),
            _ => {}
        });
        window.focus(&input.read(cx).focus_handle(cx), cx);
        if let Some(annotation) = self.annotation.as_mut() {
            annotation.input = Some(input);
            annotation._events = Some(events);
        }
        cx.notify();
    }

    pub(super) fn dismiss_selection_annotation(&mut self, cx: &mut Context<Self>) {
        self.annotation = None;
        crate::markdown::selection::hold(cx.entity_id().as_u64(), false);
        cx.notify();
    }

    fn submit_selection_annotation(&mut self, cx: &mut Context<Self>) {
        let Some(annotation) = &self.annotation else {
            return;
        };
        let Some(input) = &annotation.input else {
            return;
        };
        let note = input.read(cx).text().trim();
        if note.is_empty() {
            return;
        }
        let context = crate::context_items::chat_annotation(
            self.chat_id.as_deref().unwrap_or_default(),
            &annotation.quote,
            note,
        );
        self.dismiss_selection_annotation(cx);
        crate::markdown::selection::clear_surface(cx.entity_id().as_u64());
        cx.emit(TranscriptEvent::StageContext(context));
    }

    pub(super) fn render_selection_annotation(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let annotation = self.annotation.as_ref()?;
        let surface = cx.entity_id().as_u64();
        // A toolbar follows the highlight as the reader scrolls. An open input keeps its anchor.
        let position = if annotation.input.is_some() {
            annotation.position
        } else {
            let bounds = render::selected_bounds(surface)?;
            point(bounds.left(), bounds.top() - px(8.0))
        };
        let viewport = self.list.viewport_bounds();
        if position.y < viewport.top() || position.y > viewport.bottom() {
            return None;
        }
        let theme = Theme::of(cx).for_popup();
        let mut content = crate::popover::popover_card(&theme)
            .id("chat-selection-annotation")
            .debug_selector(|| "chat-selection-annotation".into())
            .rounded(px(10.0))
            .bg(theme.surface_dialog.opacity(1.0))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.dismiss_selection_annotation(cx)))
            .capture_any_mouse_down(cx.listener(|_, event: &gpui::MouseDownEvent, _, cx| {
                if event.button == MouseButton::Left {
                    crate::markdown::selection::hold(cx.entity_id().as_u64(), true);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| {
                    crate::markdown::selection::hold(cx.entity_id().as_u64(), true);
                    cx.stop_propagation();
                }),
            )
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.dismiss_selection_annotation(cx);
                    window.focus(&this.selection_focus, cx);
                    cx.stop_propagation();
                }
            }));
        if let Some(input) = annotation.input.clone() {
            let enabled = !input.read(cx).text().trim().is_empty();
            content = content
                .w(px(260.0))
                .p(px(8.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(div().flex_1().min_w_0().child(input))
                .child(
                    div()
                        .id("chat-annotation-add")
                        .debug_selector(|| "chat-annotation-add".into())
                        .role(gpui::Role::Button)
                        .aria_label("Add to composer")
                        .tab_index(0)
                        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                this.submit_selection_annotation(cx);
                                cx.stop_propagation();
                            }
                        }))
                        .size(px(24.0))
                        .flex_none()
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(if enabled {
                            theme.accent
                        } else {
                            theme.accent.opacity(0.4)
                        })
                        .text_color(theme.on_accent)
                        .cursor_pointer()
                        .on_click(
                            cx.listener(|this, _, _, cx| this.submit_selection_annotation(cx)),
                        )
                        .child(
                            crate::icons::icon(crate::icons::ARROW_UP)
                                .size(px(13.0))
                                .text_color(theme.on_accent),
                        ),
                );
        } else {
            content = content
                .px(px(10.0))
                .py(px(6.0))
                .cursor_pointer()
                .role(gpui::Role::Button)
                .aria_label("Annotate selected text")
                .tab_index(0)
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        this.edit_selection_annotation(window, cx);
                        cx.stop_propagation();
                    }
                }))
                .flex()
                .items_center()
                .gap(px(6.0))
                .on_click(
                    cx.listener(|this, _, window, cx| this.edit_selection_annotation(window, cx)),
                )
                .child(
                    crate::icons::icon(crate::icons::PEN)
                        .size(px(13.0))
                        .text_color(theme.text),
                )
                .child("Annotate");
        }
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(position)
                    .anchor(Anchor::BottomLeft)
                    .snap_to_window_with_margin(px(8.0))
                    .child(content.occlude()),
            )
            .priority(2)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext;

    #[gpui::test]
    fn native_chat_annotation_stages_quote_and_note(cx: &mut gpui::TestAppContext) {
        let _selection = crate::markdown::selection::test_state_lock();
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::dark());
            crate::settings::init(crate::settings::UiSettings::default(), dir.path(), cx);
            crate::composer::init(cx, Default::default());
        });
        let state = cx.new(|_| AppState::new());
        let window = cx.add_window(|_, cx| Transcript::new(state, cx));
        let transcript = window.root(cx).unwrap();
        let staged = Rc::new(RefCell::new(Vec::new()));
        let _events = cx.update({
            let staged = staged.clone();
            let transcript = transcript.clone();
            move |cx| {
                cx.subscribe(&transcript, move |_, event: &TranscriptEvent, _| {
                    if let TranscriptEvent::StageContext(context) = event {
                        staged.borrow_mut().push(context.clone());
                    }
                })
            }
        });
        window
            .update(cx, |this, window, cx| {
                this.chat_id = Some("chat".into());
                this.annotation = Some(SelectionAnnotation {
                    quote: "Selected response text".into(),
                    position: point(px(100.0), px(200.0)),
                    input: None,
                    _events: None,
                });
                this.edit_selection_annotation(window, cx);
                assert!(
                    this.annotation
                        .as_ref()
                        .unwrap()
                        .input
                        .as_ref()
                        .unwrap()
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                );
                this.submit_selection_annotation(cx);
                assert!(this.annotation.is_some(), "An empty note is not submitted");
                let input = this.annotation.as_ref().unwrap().input.clone().unwrap();
                input.update(cx, |input, cx| input.set_text("Please check this", cx));
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear())
            .unwrap();
        let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
        let card = visual
            .debug_bounds("chat-selection-annotation")
            .expect("annotation card is painted");
        let button = visual
            .debug_bounds("chat-annotation-add")
            .expect("submit button is painted");
        assert!(
            card.size.height <= px(44.0),
            "a short note has no spare text row: {card:?}"
        );
        assert!(
            (f32::from(button.top() - card.top()) - f32::from(card.bottom() - button.bottom()))
                .abs()
                < 1.0
        );
        cx.simulate_keystrokes(window.into(), "shift-enter");
        transcript.read_with(cx, |this, _| assert!(this.annotation.is_some()));
        cx.simulate_keystrokes(window.into(), "enter");
        transcript.read_with(cx, |this, _| assert!(this.annotation.is_none()));
        assert_eq!(staged.borrow().len(), 1);
        let context = &staged.borrow()[0];
        assert_eq!(context.label, "Annotation");
        assert_eq!(
            context.body,
            "> Selected response text\n\nPlease check this"
        );
    }
}
