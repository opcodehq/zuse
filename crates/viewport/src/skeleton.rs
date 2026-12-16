//! Placeholder shapes that stand in for list rows while they load.
use crate::palette;
use gpui::{prelude::*, *};

/// The faint fill shared by placeholder shapes and soft row highlights.
pub(crate) fn fill() -> Hsla {
    palette::tone(hsla(0., 0., 1., 0.06), hsla(0., 0., 0., 0.05))
}

/// A rounded bar standing in for a line of text.
pub(crate) fn bar(width: impl Into<Length>, height: f32) -> Div {
    div()
        .w(width.into())
        .h(px(height))
        .flex_none()
        .rounded_full()
        .bg(fill())
}

/// Makes `row` breathe. Each `index` starts a little later than the one
/// above it, so the pulse ripples down the list.
pub(crate) fn pulse(row: Div, id: &'static str, index: usize) -> AnyElement {
    row.with_animation(
        (id, index),
        Animation::new(std::time::Duration::from_millis(1400)).repeat(),
        move |row, progress| {
            let phase = (progress + index as f32 * 0.12).fract();
            let wave = 0.5 - 0.5 * (phase * std::f32::consts::TAU).cos();
            row.opacity(0.45 + 0.55 * wave)
        },
    )
    .into_any_element()
}

/// Widths that make a stack of placeholder rows look like real, uneven text.
pub(crate) fn width(index: usize, widths: &[f32]) -> Length {
    relative(widths[index % widths.len()]).into()
}
