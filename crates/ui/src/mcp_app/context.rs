//! What a view is told about the app around it: the standard's host context,
//! with Zuse's look under its CSS names.
use crate::theme::Theme;
use gpui::transparent_black;
use serde_json::{Map, Value, json};

/// The part of the look that is the same in every theme.
const FIXED: &[(&str, &str)] = &[
    ("--border-radius-xs", "4px"),
    ("--border-radius-sm", "6px"),
    ("--border-radius-md", "8px"),
    ("--border-radius-lg", "12px"),
    ("--border-radius-xl", "16px"),
    ("--border-radius-full", "9999px"),
    ("--border-width-regular", "1px"),
    // The page can't load the app's fonts, so it gets the computer's.
    ("--font-sans", "ui-sans-serif, system-ui, sans-serif"),
    ("--font-mono", "ui-monospace, monospace"),
    ("--font-weight-normal", "400"),
    ("--font-weight-medium", "500"),
    ("--font-weight-semibold", "600"),
    ("--font-weight-bold", "700"),
    ("--font-text-xs-size", "12px"),
    ("--font-text-sm-size", "13px"),
    ("--font-text-md-size", "14px"),
    ("--font-text-lg-size", "16px"),
    ("--font-text-xs-line-height", "1.5"),
    ("--font-text-sm-line-height", "1.5"),
    ("--font-text-md-line-height", "1.5"),
    ("--font-text-lg-line-height", "1.5"),
    ("--font-heading-xs-size", "13px"),
    ("--font-heading-sm-size", "14px"),
    ("--font-heading-md-size", "16px"),
    ("--font-heading-lg-size", "18px"),
    ("--font-heading-xl-size", "24px"),
];

pub(super) fn host_context(theme: &Theme, full_screen: bool, locale: &str) -> Value {
    let colors = [
        ("--color-background-primary", theme.bg),
        ("--color-background-secondary", theme.surface_card),
        ("--color-background-tertiary", theme.surface_raised),
        ("--color-background-inverse", theme.solid),
        ("--color-background-ghost", transparent_black()),
        ("--color-background-info", theme.accent_wash),
        ("--color-background-disabled", theme.surface_raised),
        ("--color-text-primary", theme.text),
        ("--color-text-secondary", theme.text_muted),
        ("--color-text-tertiary", theme.text_faint),
        ("--color-text-inverse", theme.on_solid),
        ("--color-text-ghost", theme.text_faint),
        ("--color-text-info", theme.text_strong),
        ("--color-text-danger", theme.danger),
        ("--color-text-success", theme.success),
        ("--color-text-warning", theme.warning),
        ("--color-text-disabled", theme.text_faint),
        ("--color-border-primary", theme.border_strong),
        ("--color-border-secondary", theme.border),
        ("--color-border-tertiary", theme.border),
        ("--color-border-inverse", theme.solid),
        ("--color-border-ghost", transparent_black()),
        ("--color-border-info", theme.accent),
        ("--color-border-danger", theme.danger),
        ("--color-border-success", theme.success),
        ("--color-border-warning", theme.warning),
        ("--color-border-disabled", theme.border),
        ("--color-ring-primary", theme.accent),
        ("--color-ring-secondary", theme.border_strong),
        ("--color-ring-inverse", theme.solid),
        ("--color-ring-info", theme.accent),
        ("--color-ring-danger", theme.danger),
        ("--color-ring-success", theme.success),
        ("--color-ring-warning", theme.warning),
    ];
    let mut variables = Map::new();
    variables.extend(colors.map(|(name, color)| (name.into(), color.to_string().into())));
    variables.extend(
        FIXED
            .iter()
            .map(|&(name, value)| (name.into(), value.into())),
    );
    json!({
        "theme": if theme.appearance.is_dark() { "dark" } else { "light" },
        "displayMode": if full_screen { "fullscreen" } else { "inline" },
        "locale": locale,
        "platform": "desktop",
        "deviceCapabilities": { "touch": false, "hover": true },
        "styles": { "variables": variables },
    })
}
