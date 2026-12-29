//! Context occupancy is read from the replicated chat snapshot, never local CLI state.
//!
//! The composer's usage indicator: one ring button in the toolbar (between
//! the model pill and the send key) whose glass card stacks the context
//! window section above the plan-usage section ([`crate::account_usage`]).
use crate::localization::message as tr;
use crate::theme::Theme;
use gpui::{SharedString, div, prelude::*, px};
use zuse_i18n::messages as msg;
use zuse_protocol::ContextUsage;
use zuse_viewport::privacy::SensitiveText;

/// Usage card geometry: a compact `w-[240px]` card, `px-3 py-2.5` sections
/// with `gap-2` rows.
pub(crate) const CARD_WIDTH: f32 = 240.0;
/// With a paragraph to read in it.
pub(crate) const WIDE_CARD_WIDTH: f32 = 272.0;
const SECTION_PAD_X: f32 = 12.0;
const SECTION_PAD_Y: f32 = 10.0;
const SECTION_GAP: f32 = 8.0;
const METER_HEIGHT: f32 = 6.0;
/// The ring button matches the toolbar's other 28px icon buttons.
const RING_BUTTON_SIZE: f32 = 28.0;
const RING_DIAMETER: f32 = 14.0;
/// At or past this share of the window the ring and meter turn amber.
const HIGH_FRACTION: f64 = 0.9;

/// whether the indicator has anything to measure against: harnesses that
/// never report a window (antigravity) get no context section at all, rather
/// than a permanently empty meter.
pub fn has_window(usage: Option<ContextUsage>) -> bool {
    usage
        .and_then(|usage| usage.window)
        .is_some_and(|window| window > 0)
}

/// Compact token counts: `999`, `241.4K`, `1M`, `1.2M`. Pure.
pub(crate) fn format_tokens(count: u64) -> String {
    fn compact(value: f64, suffix: &str) -> String {
        let rounded = (value * 10.0).round() / 10.0;
        if rounded.fract() == 0.0 {
            format!("{rounded:.0}{suffix}")
        } else {
            format!("{rounded:.1}{suffix}")
        }
    }
    match count {
        0..=999 => count.to_string(),
        // 999,950+ would round up to "1000K".
        1_000..=999_949 => compact(count as f64 / 1_000.0, "K"),
        _ => compact(count as f64 / 1_000_000.0, "M"),
    }
}

/// The context section's readings, when a window is reported. Pure.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ContextReading {
    /// `241.4K / 1M`, or just the window while no turn has reported tokens.
    pub header: String,
    /// Share of the window in use, 0..=1; `None` until tokens are reported.
    pub fraction: Option<f64>,
    pub available: Option<String>,
}

pub(crate) fn reading(usage: Option<ContextUsage>) -> Option<ContextReading> {
    let usage = usage?;
    let window = usage.window.filter(|window| *window > 0)?;
    Some(match usage.tokens {
        Some(tokens) => ContextReading {
            header: format!("{} / {}", format_tokens(tokens), format_tokens(window)),
            fraction: Some((tokens as f64 / window as f64).clamp(0.0, 1.0)),
            available: Some(format_tokens(window.saturating_sub(tokens))),
        },
        None => ContextReading {
            header: format_tokens(window),
            fraction: None,
            available: None,
        },
    })
}

/// The toolbar's ring button: a 14px progress ring in a quiet 28px key.
/// `open` holds the hover wash while the card is up; `high` tints amber.
pub(crate) fn ring_button(
    fraction: Option<f32>,
    high: bool,
    open: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id("composer-usage")
        .flex_none()
        .size(px(RING_BUTTON_SIZE))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(7.0))
        .cursor_pointer()
        .when(open, |s| s.bg(theme.muted_fill().opacity(0.6)))
        .hover(|s| s.bg(theme.muted_fill().opacity(0.6)))
        .child(ring(fraction, high, theme))
}

/// The ring alone: `high` tints it amber.
pub(crate) fn ring(fraction: Option<f32>, high: bool, theme: &Theme) -> gpui::AnyElement {
    let color = if high {
        theme.warning
    } else {
        theme.text_muted
    };
    zuse_viewport::context_status::progress_ring(
        fraction,
        color,
        color.opacity(0.25),
        RING_DIAMETER,
    )
}

/// One usage card section: `px-3 py-2.5` with `gap-2` between its rows.
pub(crate) fn section(theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(SECTION_GAP))
        .px(px(SECTION_PAD_X))
        .py(px(SECTION_PAD_Y))
        .text_size(crate::typography::text_xs())
        .text_color(theme.text)
}

/// `label … value` on one line; the value never wraps.
pub(crate) fn value_row(
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    color: gpui::Hsla,
) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .text_color(color)
        .child(div().min_w_0().truncate().child(SensitiveText::new(label)))
        .child(div().flex_none().child(SensitiveText::new(value)))
}

/// A section's title row: medium label, muted value.
pub(crate) fn title_row(
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    theme: &Theme,
) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(SensitiveText::new(label)),
        )
        .child(
            div()
                .flex_none()
                .text_color(theme.text_muted)
                .child(SensitiveText::new(value)),
        )
}

/// The usage meter: ordered-dither density, accent up to `fraction`, amber
/// when `high`.
pub(crate) fn dither_meter(fraction: f64, high: bool, theme: &Theme) -> gpui::Div {
    let on = if high { theme.warning } else { theme.accent };
    crate::dither_bar::dither_bar(fraction as f32, on, theme).h(px(METER_HEIGHT))
}

/// The card's context section, when the harness reports a window.
pub(crate) fn context_section(
    usage: Option<ContextUsage>,
    theme: &Theme,
    cx: &gpui::App,
) -> Option<gpui::Div> {
    let reading = reading(usage)?;
    let section = section(theme).child(title_row("Context", reading.header, theme));
    Some(match reading.fraction {
        Some(fraction) => section
            .child(dither_meter(fraction, fraction >= HIGH_FRACTION, theme))
            .child(value_row(
                "Window used",
                format!("{:.1}%", fraction * 100.0),
                theme.text_muted,
            ))
            .child(value_row(
                "Available",
                reading.available.unwrap_or_default(),
                theme.text_muted.opacity(0.7),
            )),
        None => section.child(div().text_color(theme.text_muted.opacity(0.7)).child(tr(
            cx,
            msg::chat::chat_composer_usage_appears_after_the_first_response,
        ))),
    })
}

/// Whether the context reading alone warrants the amber ring.
pub(crate) fn is_high(usage: Option<ContextUsage>) -> bool {
    reading(usage)
        .and_then(|reading| reading.fraction)
        .is_some_and(|fraction| fraction >= HIGH_FRACTION)
}
