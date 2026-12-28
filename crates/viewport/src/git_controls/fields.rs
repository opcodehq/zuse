//! How the panel frames what people type in it.
use super::*;

impl GitControls {
    fn frame(&self, focused: bool) -> Div {
        let colors = self.colors;
        div()
            .w_full()
            .min_w_0()
            .rounded(px(7.))
            .border_1()
            .border_color(if focused {
                colors.text.opacity(0.35)
            } else {
                colors.border
            })
            .bg(colors.text.opacity(0.03))
            .text_size(px(12.))
            .line_height(px(18.))
    }

    pub(super) fn line_field(&self, input: &Entity<InputState>, window: &Window, cx: &App) -> Div {
        self.frame(input.focus_handle(cx).is_focused(window))
            .h(px(28.))
            .px(px(8.))
            .flex()
            .items_center()
            .child(input.clone())
    }

    /// Longer text over a row of what can be done with it.
    pub(super) fn text_box(&self, focused: bool, text: Div, actions: Vec<AnyElement>) -> Div {
        self.frame(focused)
            .flex()
            .flex_col()
            .child(text.px(px(8.)).pt(px(6.)).pb(px(4.)))
            .when(!actions.is_empty(), |frame| {
                frame.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(4.))
                        .pb(px(4.))
                        .children(actions),
                )
            })
    }
}
