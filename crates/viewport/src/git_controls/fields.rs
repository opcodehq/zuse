//! The pieces the panel's cards are made of.
use super::*;

/// Where text and the first icon of a row start inside a card.
pub(super) const INSET: Pixels = px(12.);

impl GitControls {
    pub(super) fn card(&self, focused: bool) -> Div {
        let colors = self.colors;
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .rounded(px(12.))
            .border_1()
            .border_color(if focused {
                colors.text.opacity(0.28)
            } else {
                colors.border
            })
            .bg(self.card_fill())
    }

    /// Opaque, so that placeholder lines can stand in for the text under them.
    fn card_fill(&self) -> Hsla {
        let colors = self.colors;
        colors.background.blend(colors.text.opacity(0.025))
    }

    pub(super) fn divider(&self) -> Div {
        div()
            .flex_none()
            .h(px(1.))
            .w_full()
            .bg(self.colors.border.opacity(0.7))
    }

    /// A card's last row: its buttons.
    pub(super) fn action_row(&self) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .pb(px(8.))
    }

    /// One-line input with its own frame.
    pub(super) fn line_field(&self, input: &Entity<InputState>, window: &Window, cx: &App) -> Div {
        self.card(input.focus_handle(cx).is_focused(window))
            .rounded(px(7.))
            .h(px(28.))
            .px(px(10.))
            .justify_center()
            .text_size(px(12.))
            .child(privacy::editor(input))
    }

    /// Text of a card that Zuse can write. Until it arrives, an empty field
    /// shows `lines` where it will be.
    pub(super) fn prose(
        &self,
        field: Field,
        lines: usize,
        editor: impl IntoElement,
        cx: &App,
    ) -> Div {
        let waiting = self.is_writing(field) && self.is_blank(field, cx);
        div()
            .px(INSET)
            .text_size(px(13.))
            .line_height(px(20.))
            .child(
                div()
                    .debug_selector(move || format!("git-{field:?}-{lines}"))
                    .relative()
                    .child(editor)
                    .when(waiting, |text| {
                        text.child(self.placeholder_lines(lines, cx))
                    }),
            )
    }

    fn placeholder_lines(&self, lines: usize, cx: &App) -> Div {
        const WIDTHS: [f32; 3] = [0.58, 0.92, 0.74];
        let ink = self.colors.text;
        let still = cx.reduce_motion();
        div().absolute().inset_0().bg(self.card_fill()).children(
            WIDTHS.iter().take(lines).enumerate().map(|(index, width)| {
                let bar = div()
                    .h(px(8.))
                    .w(relative(*width))
                    .rounded(px(4.))
                    .bg(ink.opacity(0.1));
                let bar = if still {
                    bar.into_any_element()
                } else {
                    // Each line follows the one above it.
                    let delay = index as f32 * 0.14;
                    bar.with_animation(
                        ("git-writing-line", lines * 4 + index),
                        Animation::new(std::time::Duration::from_millis(1400)).repeat(),
                        move |bar, time| {
                            let wave = ((time - delay) * std::f32::consts::TAU).sin();
                            bar.bg(ink.opacity(0.11 + 0.06 * wave))
                        },
                    )
                    .into_any_element()
                };
                div().h(px(20.)).flex().items_center().child(bar)
            }),
        )
    }

    pub(super) fn button(&self, id: impl Into<ElementId>, text: String) -> Stateful<Div> {
        div()
            .id(id)
            .role(Role::Button)
            .flex_none()
            .cursor_pointer()
            .h(px(26.))
            .flex()
            .items_center()
            .px(px(11.))
            .rounded(px(8.))
            .border_1()
            .border_color(self.colors.border)
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .child(text)
            .when(self.pending.is_some(), |d| d.opacity(0.45))
    }

    /// The one filled button a view offers.
    pub(super) fn primary_button(&self, id: impl Into<ElementId>, text: String) -> Stateful<Div> {
        let fill = crate::palette::action_fill();
        self.button(id, text)
            .border_color(fill)
            .bg(fill)
            .text_color(crate::palette::on_solid(fill))
            .hover(move |button| button.bg(fill.opacity(0.88)))
    }

    /// The filled button once its form can be sent; until then a dim one that
    /// does nothing.
    pub(super) fn submit_button(
        &self,
        id: &'static str,
        text: String,
        ready: bool,
        submit: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if !ready {
            return self.button(id, text).opacity(0.45);
        }
        self.primary_button(id, text)
            .on_click(cx.listener(move |this, _, _, cx| submit(this, cx)))
    }

    pub(super) fn quiet_button(&self, id: impl Into<ElementId>, text: String) -> Stateful<Div> {
        let (hover, ink) = (self.colors.text.opacity(0.07), self.colors.text);
        self.button(id, text)
            .border_color(gpui::transparent_black())
            .text_color(self.colors.muted)
            .hover(move |button| button.bg(hover).text_color(ink))
    }
}
