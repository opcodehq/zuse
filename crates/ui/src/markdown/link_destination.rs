//! Destination disclosure is local text only. Never fetch link previews.
use crate::theme::Theme;
use gpui::{AnyElement, App, Context, Render, SharedString, Window, div, prelude::*, px};
use std::ops::Range;
use zuse_viewport::privacy::{self, SensitiveText};

pub struct Destination(
    pub String,
    pub std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
);
impl Render for Destination {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        destination_card(&self.0, self.1.clone(), window, cx)
    }
}
fn viewport_limits(width: f32, height: f32) -> (f32, f32) {
    (
        (width - 24.).clamp(1., 360.),
        (height - 80.).clamp(1., 160.),
    )
}
/// Invisible break opportunities let even a single long path segment wrap.
/// This presentation string never replaces the original link destination.
/// `parts` of the address move with the letters they hold.
fn breakable_url(url: &str, parts: Vec<Range<usize>>) -> (String, Vec<Range<usize>>) {
    use unicode_segmentation::UnicodeSegmentation;
    const BREAK: &str = "\u{200b}";
    let letters: Vec<_> = url.grapheme_indices(true).collect();
    let text: Vec<_> = letters.iter().map(|(_, letter)| *letter).collect();
    let moved = |at: usize| {
        let before = letters.partition_point(|(start, _)| *start < at);
        at + before.saturating_sub(1) * BREAK.len()
    };
    let parts = parts.into_iter();
    let parts = parts.map(|part| moved(part.start)..moved(part.end));
    (text.join(BREAK), parts.collect())
}
pub fn destination_card(
    url: &str,
    bounds: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let theme = Theme::of(cx);
    let (max_width, height) = viewport_limits(
        window.viewport_size().width.into(),
        window.viewport_size().height.into(),
    );
    let (text, hidden) = breakable_url(url, privacy::hidden_in(url, cx));
    let text = SharedString::from(text);
    // GPUI measures hover tooltips with min-content constraints. Use the
    // shaped text width so short URLs stay on one line despite wrap points.
    let natural_width = window
        .text_system()
        .shape_line(
            text.clone(),
            px(11.),
            &[window.text_style().to_run(text.len())],
            None,
        )
        .width();
    let width = (f32::from(natural_width).ceil() + 14.).min(max_width);
    div()
        .id("web-destination-card")
        .relative()
        .child(
            gpui::canvas(|_, _, _| (), move |rect, _, _, _| bounds.set(Some(rect)))
                .absolute()
                .size_full(),
        )
        .w(px(width))
        .max_w(px(width))
        .px(px(6.))
        .py(px(4.))
        .rounded(px(4.))
        .border_1()
        .border_color(theme.border_strong)
        .bg(theme.surface_raised)
        .shadow_sm()
        .text_size(px(11.))
        .line_height(px(14.))
        .text_color(theme.text)
        .flex()
        .flex_col()
        .child(
            div()
                .id("web-destination-scroll")
                .max_h(px(height))
                .overflow_y_scroll()
                .child(SensitiveText::new(text).hiding(hidden)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::breakable_url;

    #[test]
    fn parts_of_an_address_keep_their_letters_between_the_breaks() {
        let url = "https://e.co/é?key=abc";
        let part = |text: &str| {
            let start = url.find(text).unwrap();
            start..start + text.len()
        };
        let (text, parts) = breakable_url(url, vec![part("https"), part("é?"), part("abc")]);
        let shown = parts
            .into_iter()
            .map(|part| text[part].replace('\u{200b}', ""));
        assert_eq!(shown.collect::<Vec<_>>(), ["https", "é?", "abc"]);
        assert_eq!(text.replace('\u{200b}', ""), url);
    }
}
