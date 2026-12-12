//! Wallpaper-derived accents and subtle surface tints. User theme choices stay intact.
use gpui::{App, Global};
use zuse_theme::{AccentRoles, Color, ThemeVariant};

/// Quantized dominant colour, favouring chromatic regions over neutral pixels.
/// Sampling is bounded by the caller; transparent pixels do not influence it.
pub(crate) fn extract(pixels: impl IntoIterator<Item = [u8; 4]>) -> Option<Color> {
    let mut bins = vec![(0.0_f64, [0.0_f64; 3]); 4096];
    for [r, g, b, a] in pixels {
        if a < 128 {
            continue;
        }
        let high = r.max(g).max(b) as f64;
        let low = r.min(g).min(b) as f64;
        let saturation = (high - low) / high.max(1.0);
        let weight = (0.2 + saturation * saturation) * a as f64 / 255.0;
        let index = ((r as usize >> 4) << 8) | ((g as usize >> 4) << 4) | (b as usize >> 4);
        let (count, channels) = &mut bins[index];
        *count += weight;
        for (sum, channel) in channels.iter_mut().zip([r, g, b]) {
            *sum += channel as f64 * weight;
        }
    }
    let (count, channels) = bins.into_iter().max_by(|a, b| a.0.total_cmp(&b.0))?;
    (count > 0.0).then(|| {
        Color::rgb(
            (channels[0] / count).round() as u8,
            (channels[1] / count).round() as u8,
            (channels[2] / count).round() as u8,
        )
    })
}

pub(crate) fn active(cx: &App) -> Option<Color> {
    let settings = super::current(cx);
    if settings.wallpaper_theme_colors && settings.new_thread_composer_background.is_some() {
        settings.wallpaper_color
    } else {
        None
    }
}

pub(crate) fn tint_variant(variant: &mut ThemeVariant, color: Color) {
    let neutral = if variant.appearance.is_dark() {
        Color::BLACK
    } else {
        Color::WHITE
    };
    let tint = color.mix(
        neutral,
        if variant.appearance.is_dark() {
            0.88
        } else {
            0.94
        },
    );
    let colors = &mut variant.colors;
    for surface in [
        &mut colors.background,
        &mut colors.shell,
        &mut colors.raised,
        &mut colors.card,
        &mut colors.dialog,
        &mut colors.overlay,
        &mut colors.input,
    ] {
        *surface = surface.mix(tint, 0.4);
    }
    // Interactive roles use the existing contrast-aware accent derivation.
    variant.accent = AccentRoles::derive(color, variant.appearance, colors.background);
    colors.hover = variant.accent.primary.with_alpha(0.09);
    colors.active = variant.accent.primary.with_alpha(0.15);
    colors.selected = variant.accent.primary.with_alpha(0.12);
    colors.border = variant.accent.primary.with_alpha(0.14);
    colors.border_strong = variant.accent.primary.with_alpha(0.3);
    variant.terminal.background = variant.terminal.background.mix(tint, 0.4);
    variant.terminal.selection = variant.accent.selection;
    // Theme::from_variant hardens text against every surface after this overlay.
}

pub fn set_enabled(enabled: bool, cx: &mut App) {
    super::update(super::SavePolicy::Immediate, cx, |settings| {
        settings.wallpaper_theme_colors = enabled
    });
    crate::appearance::apply(cx);
    ensure_color(cx);
    cx.refresh_windows();
}

#[derive(Default)]
struct PendingColor(Option<String>);
impl Global for PendingColor {}

/// Backfill an existing wallpaper saved before colour extraction was introduced.
pub(crate) fn ensure_color(cx: &mut App) {
    let settings = super::current(cx);
    if !settings.wallpaper_theme_colors || settings.wallpaper_color.is_some() {
        return;
    }
    let Some(background) = settings.new_thread_composer_background else {
        return;
    };
    if cx
        .try_global::<PendingColor>()
        .is_some_and(|pending| pending.0.as_ref() == Some(&background.path))
    {
        return;
    }
    cx.set_global(PendingColor(Some(background.path.clone())));
    cx.spawn(async move |cx| {
        let path = background.path.clone();
        let color = cx
            .background_executor()
            .spawn(async move {
                let bytes = std::fs::read(path).ok()?;
                let image = crate::new_thread_background_image::decode(&bytes)
                    .ok()?
                    .thumbnail(64, 64)
                    .to_rgba8();
                extract(image.pixels().map(|pixel| pixel.0))
            })
            .await;
        cx.update(|cx| {
            if super::current(cx)
                .new_thread_composer_background
                .as_ref()
                .map(|bg| &bg.path)
                != Some(&background.path)
            {
                return;
            }
            if let Some(color) = color {
                super::update(super::SavePolicy::Immediate, cx, |settings| {
                    settings.wallpaper_color = Some(color)
                });
                crate::appearance::apply(cx);
            }
        });
    })
    .detach();
}
