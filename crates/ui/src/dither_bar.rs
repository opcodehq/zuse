//! Usage and load bars drawn in the app's ordered-dither style: the same 2px
//! Bayer cells as the send key and the usage meter, densest at the fill's
//! leading edge, over a sparse dotted track.
use crate::theme::Theme;
use gpui::{Hsla, ParentElement, Styled, div, px};

/// The bar's default height: three rows of 2px cells.
pub(crate) const DITHER_BAR_HEIGHT: f32 = 6.0;

/// How loaded a resource is, by the fraction in use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Load {
    Normal,
    Elevated,
    Critical,
}

/// Above 70% a resource is elevated, above 90% critical.
pub(crate) fn load_level(fraction: f32) -> Load {
    if fraction > 0.9 {
        Load::Critical
    } else if fraction > 0.7 {
        Load::Elevated
    } else {
        Load::Normal
    }
}

/// The theme's success, warning or danger tone for a load.
pub(crate) fn load_color(fraction: f32, theme: &Theme) -> Hsla {
    match load_level(fraction) {
        Load::Normal => theme.success,
        Load::Elevated => theme.warning,
        Load::Critical => theme.danger,
    }
}

/// The track's dust: the muted ink, faint enough for both themes.
fn track_color(theme: &Theme) -> Hsla {
    theme.text_muted.opacity(0.3)
}

/// A full-width dithered bar filled to `fraction` in `fill`. Callers can
/// override its width or height; it paints whatever box it gets.
pub(crate) fn dither_bar(fraction: f32, fill: Hsla, theme: &Theme) -> gpui::Div {
    div()
        .relative()
        .flex_none()
        .w_full()
        .h(px(DITHER_BAR_HEIGHT))
        .child(zuse_viewport::dither::meter(
            fraction.clamp(0.0, 1.0),
            fill,
            track_color(theme),
        ))
}

/// A machine resource bar (CPU, memory, disk): green, amber past 70%, red
/// past 90%.
pub(crate) fn load_bar(fraction: f32, theme: &Theme) -> gpui::Div {
    dither_bar(fraction, load_color(fraction, theme), theme)
}
