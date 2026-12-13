//! Shared application action treatment for native and browser surfaces.
use gpui::{prelude::*, *};

pub fn solid_action(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    enabled: bool,
    primary: bool,
) -> Stateful<Div> {
    let name = name.into();
    let fill = if primary {
        crate::palette::action_fill()
    } else {
        rgb(0x303230).into()
    };
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(name.clone())
        .relative()
        .h(px(28.))
        .px_3()
        .rounded(px(8.))
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center()
        .gap_2()
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(crate::palette::on_solid(fill))
        .bg(fill)
        .when(!enabled, |d| d.opacity(0.45))
        .when(enabled, |d| d.cursor_pointer().hover(|d| d.opacity(0.95)))
        .child(div().relative().child(name))
}

pub fn round_icon_action(
    id: impl Into<ElementId>,
    glyph: &str,
    label: &'static str,
    enabled: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .relative()
        .size(px(28.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(0x303230))
        .when(!enabled, |d| d.opacity(0.45))
        .when(enabled, |d| d.cursor_pointer().hover(|d| d.opacity(0.85)))
        .child(
            svg()
                .path(SharedString::from(format!("icons/{glyph}.svg")))
                .size(px(14.))
                .text_color(rgb(0xffffff)),
        )
}
