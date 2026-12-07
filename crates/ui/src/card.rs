//! Cards, pills and badges shared across the app: one shape and one set of
//! colors. The colors come from the theme (`Theme::card_bg`, `pill_bg`,
//! `tint` and friends), so changing the theme, or one token, restyles every
//! card at once. Build cards from these rather than styling divs by hand.
use gpui::{
    AnyElement, Div, ElementId, Hsla, ParentElement, SharedString, Stateful, Styled, div,
    prelude::*, px,
};

use crate::theme::Theme;

/// Every card's corner radius.
pub(crate) const CARD_RADIUS: f32 = 16.0;
/// Toolbar pills: the section tabs, icon groups, Merge.
pub(crate) const PILL_HEIGHT: f32 = 32.0;
/// Pills inside a card row, like Fix.
pub(crate) const SMALL_PILL_HEIGHT: f32 = 28.0;

/// Pills' squircle corners (circular-equivalent depth), by height.
pub(crate) const PILL_SQUIRCLE: f32 = 8.0;
pub(crate) const SMALL_PILL_SQUIRCLE: f32 = 7.0;

/// Squircle corners on a filled element over an opaque `outside` surface:
/// painted square, its corners carved to a superellipse of `radius`'s depth
/// (and `edge` stroked along the curve) by [`crate::squircle::corners`].
/// Over glass, where carved corners couldn't match the backdrop, a plain
/// `radius` stands in.
pub(crate) fn squircle<E: Styled + ParentElement>(
    element: E,
    radius: f32,
    outside: Hsla,
    edge: Option<Hsla>,
    theme: &Theme,
) -> E {
    if theme.is_glass() {
        element.rounded(px(radius))
    } else {
        element
            .relative()
            .child(crate::squircle::corners(radius, outside, edge))
    }
}

/// A card's fill (and over glass its radius and hairline edge), without the
/// carved corners of [`card_corners`].
fn card_fill<E: Styled>(element: E, theme: &Theme) -> E {
    let element = element.bg(theme.card_bg());
    if theme.is_glass() {
        element
            .rounded(px(CARD_RADIUS))
            .border_1()
            .border_color(theme.card_border())
    } else {
        // No element border: it would sit outside the carving overlay (an
        // absolute child starts inside the border), so the overlay strokes
        // the edge along the squircle instead.
        element.relative()
    }
}

/// A card's carved squircle corners and edge, on an opaque theme. Append it
/// after the card's content, so rows that paint a background (a hover wash)
/// stay beneath the curve.
pub(crate) fn card_corners(theme: &Theme) -> Option<AnyElement> {
    (!theme.is_glass()).then(|| {
        crate::squircle::corners(CARD_RADIUS, theme.panel_bg(), Some(theme.card_border()))
            .into_any_element()
    })
}

/// The card surface on any element: squircle corners, fill and hairline
/// edge, on the page's own tone. For content without row backgrounds; cards
/// whose rows paint use [`card_base`] and append [`card_corners`] last.
pub(crate) fn card_surface<E: Styled + ParentElement>(element: E, theme: &Theme) -> E {
    card_fill(element, theme).children(card_corners(theme))
}

/// A card without its corners yet: the caller appends [`card_corners`]
/// after its rows.
pub(crate) fn card_base(theme: &Theme) -> Div {
    card_fill(card_base_layout(), theme)
}

fn card_base_layout() -> Div {
    div().min_w_0().overflow_hidden().flex().flex_col()
}

/// The rule between rows of a card, inset `inset` from both sides.
pub(crate) fn card_divider(inset: f32, theme: &Theme) -> Div {
    div()
        .flex_none()
        .mx(px(inset))
        .h(px(1.0))
        .bg(theme.card_divider())
}

/// A pill: a fully round group on the pill fill.
pub(crate) fn pill(theme: &Theme) -> Div {
    squircle(
        div()
            .flex_none()
            .h(px(PILL_HEIGHT))
            .bg(theme.pill_bg())
            .flex()
            .items_center(),
        PILL_SQUIRCLE,
        theme.panel_bg(),
        None,
        theme,
    )
}

/// A small text button on the pill fill, like a row's Fix.
pub(crate) fn pill_button(id: impl Into<ElementId>, theme: &Theme) -> Stateful<Div> {
    let hover = theme.pill_hover();
    div()
        .id(id)
        .role(gpui::Role::Button)
        .tab_index(0)
        .flex_none()
        .h(px(SMALL_PILL_HEIGHT))
        .px(px(12.0))
        .bg(theme.pill_bg())
        .hover(move |style| style.bg(hover))
        .focus_visible(|style| style.border_1().border_color(theme.accent))
        .flex()
        .items_center()
        .gap(px(4.0))
        .text_size(crate::typography::text_sm())
        .text_color(theme.text)
        .cursor_pointer()
        .map(|el| squircle(el, SMALL_PILL_SQUIRCLE, theme.card_bg(), None, theme))
}

/// A round icon button on the pill fill.
pub(crate) fn icon_button(
    id: impl Into<ElementId>,
    glyph: &'static str,
    theme: &Theme,
) -> Stateful<Div> {
    let hover = theme.pill_hover();
    div()
        .id(id)
        .role(gpui::Role::Button)
        .tab_index(0)
        .flex_none()
        .size(px(SMALL_PILL_HEIGHT))
        .bg(theme.pill_bg())
        .hover(move |style| style.bg(hover))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(
            crate::icons::icon(glyph)
                .size(px(14.0))
                .text_color(theme.text_muted),
        )
        .map(|el| squircle(el, SMALL_PILL_SQUIRCLE, theme.card_bg(), None, theme))
}

/// A status badge: a filled glyph and a label on a soft tint of `color`.
pub(crate) fn badge(
    label: impl Into<SharedString>,
    glyph: &'static str,
    color: Hsla,
    theme: &Theme,
) -> Div {
    div()
        .flex_none()
        .h(px(20.0))
        .pl(px(5.0))
        .pr(px(8.0))
        .rounded_full()
        .bg(theme.tint(color))
        .flex()
        .items_center()
        .gap(px(4.0))
        .text_size(crate::typography::text_xs())
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(color)
        .child(
            crate::icons::icon(glyph)
                .size(px(12.0))
                .flex_none()
                .text_color(color),
        )
        .child(label.into())
}
