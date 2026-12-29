//! Authored Zuse app-palette colors for the current GPUI render pass.
use std::cell::Cell;
thread_local! { static LIGHT: Cell<bool> = const { Cell::new(false) }; }
thread_local! { static ACCENT: Cell<Option<gpui::Hsla>> = const { Cell::new(None) }; }

/// Semantic settings colors supplied by the native host for a custom theme.
/// `None` retains the authored Zuse palette (including the browser fallback).
#[derive(Clone, Copy)]
pub struct SettingsColors {
    pub frame: gpui::Hsla,
    pub card: gpui::Hsla,
    pub border: gpui::Hsla,
    pub text: gpui::Hsla,
    pub muted: gpui::Hsla,
    pub faint: gpui::Hsla,
}
thread_local! { static SETTINGS: Cell<Option<SettingsColors>> = const { Cell::new(None) }; }
pub fn set_settings(colors: Option<SettingsColors>) {
    SETTINGS.set(colors);
}
pub fn settings() -> Option<SettingsColors> {
    SETTINGS.get()
}

/// High-contrast black or white ink for an opaque accent fill.
pub fn on_solid(background: gpui::Hsla) -> gpui::Hsla {
    let c: gpui::Rgba = background.into();
    let linear = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance = 0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b);
    if luminance > 0.179 {
        gpui::black()
    } else {
        gpui::white()
    }
}

/// Theme tokens for the sidebar's usage popovers. Stock Zuse keeps its authored styling.
#[derive(Clone, Copy)]
pub struct UsageMenuColors {
    pub surface: gpui::Hsla,
    pub border: gpui::Hsla,
    pub text: gpui::Hsla,
    pub muted: gpui::Hsla,
    pub hover: gpui::Hsla,
    pub active: gpui::Hsla,
}
thread_local! { static USAGE_MENU: Cell<Option<UsageMenuColors>> = const { Cell::new(None) }; }
pub fn set_usage_menu(colors: Option<UsageMenuColors>) {
    USAGE_MENU.set(colors);
}
pub fn usage_menu() -> Option<UsageMenuColors> {
    USAGE_MENU.get()
}

/// Legacy authored accent literals are resolved here for both appearances.
const BRAND_TOKEN: u32 = 0x89ca21;
pub const CITRON: u32 = 0xe6f451;

/// Filled controls keep the bright accent even on a light canvas.
pub fn action_fill() -> gpui::Hsla {
    accent_or(gpui::rgb(CITRON).into())
}

pub fn set_accent(accent: Option<gpui::Hsla>) {
    ACCENT.set(accent);
}
/// Return the selected accent, or the authored color for the stock theme.
pub fn accent_or(default: gpui::Hsla) -> gpui::Hsla {
    ACCENT.get().unwrap_or(default)
}
pub fn set_light(light: bool) {
    LIGHT.set(light);
}
pub fn is_light() -> bool {
    LIGHT.get()
}
pub fn rgb(value: u32) -> gpui::Rgba {
    if value == BRAND_TOKEN {
        return accent_or(gpui::rgb(if is_light() { 0x707609 } else { CITRON }).into()).into();
    }
    if let Some(colors) = settings() {
        let mapped = match value {
            0x151515 | 0x121413 | 0x101010 | 0x141414 | 0x181916 | 0x181a18 => Some(colors.card),
            0x1e1e1e | 0x191c1a | 0x171717 | 0x181818 | 0x111111 | 0x191919 | 0x1a1a1a
            | 0x1d1d1d | 0x202020 | 0x222222 | 0x232323 | 0x292929 => Some(colors.frame),
            0x1f211f | 0x242424 | 0x303030 => Some(colors.border),
            0xe8e9e7 | 0xebebeb | 0xd0d0d0 | 0xe5e5e5 => Some(colors.text),
            0xa4a8a3 | 0xa3a3a3 | 0x929292 => Some(colors.muted),
            0x6b716a | 0x777777 => Some(colors.faint),
            _ => None,
        };
        if let Some(color) = mapped {
            return color.into();
        }
    }
    let value = if is_light() {
        match value {
            0x151515 => 0xf7f9f6,
            0x1e1e1e => 0xf1f5ef,
            0x121413 | 0x101010 | 0x141414 | 0x181916 | 0x181a18 => 0xffffff,
            0x191c1a | 0x171717 | 0x181818 | 0x111111 | 0x13150f | 0x10110e | 0x191a17
            | 0x1a1a1a | 0x191919 | 0x1d1d1d | 0x1c1d19 | 0x20211e => 0xe3e9e2,
            0x202020 | 0x222222 | 0x232323 | 0x24251f | 0x292929 | 0x2a2a2a | 0x2b2b28 => 0xe0e8de,
            0x343d22 | 0x2b2d26 | 0x2c351d | 0x34372c | 0x32372f => 0xe2edce,
            0x33352d | 0x343434 | 0x383838 | 0x383a34 | 0x3b3d34 | 0x444444 => 0xcdd7cc,
            0x1f211f | 0x242424 | 0x303030 | 0x30312b => 0xe1e7df,
            0xe8e9e7 | 0xebebeb | 0xd0d0d0 | 0xe5e5e5 => 0x1d261e,
            0xa4a8a3 | 0xa3a3a3 | 0x929292 => 0x5a685b,
            0x6b716a | 0x777777 => 0x748175,
            0x291719 => 0xfbe8e8,
            0x14291e => 0xe4f2e9,
            0xe5a0a0 => 0xa33f42,
            0x8ccca4 => 0x2c7149,
            value => value,
        }
    } else {
        value
    };
    gpui::rgb(value)
}
/// The block drawn over hidden text: a step from the surface to its ink.
/// Opaque, so nothing under it shows.
pub fn hidden_text() -> gpui::Hsla {
    let (surface, ink): (gpui::Hsla, gpui::Hsla) = (rgb(0x151515).into(), rgb(0xe8e9e7).into());
    surface.alpha(1.).blend(ink.opacity(0.2))
}
pub fn tone(dark: gpui::Hsla, light: gpui::Hsla) -> gpui::Hsla {
    if is_light() { light } else { dark }
}

/// The reference composer's surface and attached toolbar are separate tonal layers.
pub fn composer_background() -> gpui::Hsla {
    tone(gpui::hsla(0., 0., 0.11, 0.96), gpui::white())
}
pub fn composer_toolbar() -> gpui::Hsla {
    tone(gpui::hsla(0., 0., 0.095, 0.96), gpui::rgb(0xe9eee8).into())
}
pub fn composer_border() -> gpui::Hsla {
    tone(gpui::hsla(0., 0., 1., 0.08), gpui::rgb(0xe1e7df).into())
}
