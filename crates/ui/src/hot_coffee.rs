//! The cup of a computer that is kept awake: hot, with steam that dissolves
//! through the ordered dither as it rises. `apps/web-solid/src/ui/HotCoffee.tsx`
//! draws the same steam.
use std::f32::consts::TAU;

use gpui::{
    AppContext, Bounds, Context, Entity, Hsla, IntoElement, ParentElement, Render, RenderOnce,
    SharedString, Styled, Window, div, fill, point, px, size,
};

use crate::{icons, motion};

/// The icon's own box, which the numbers below are in.
const BOX: f32 = 24.0;
/// The steam goes from the cup's rim to a little above the icon.
const RIM: f32 = 8.2;
const TOP: f32 = -5.0;
const LOOP_SECONDS: f32 = 3.2;
/// The frame that shows without motion.
const STILL: f32 = 0.6;

/// How dense the steam is at `(x, y)`, and how much of it the dither cuts away.
/// `t` runs from 0 to 1 and then repeats without a seam.
fn steam(x: f32, y: f32, t: f32) -> (f32, f32) {
    let rise = (RIM - y) / (RIM - TOP);
    if !(0.0..=1.0).contains(&rise) {
        return (0.0, 1.0);
    }
    let density: f32 = [(7.4, 0.0), (12.6, 0.18)]
        .into_iter()
        .map(|(wisp, phase)| {
            let sway = (0.3 + 1.5 * rise) * (TAU * (rise * 0.8 - t + phase)).sin();
            let off = (x - wisp - sway) / (0.95 + 0.7 * rise);
            let puff = 0.7 + 0.3 * (TAU * (rise * 1.1 - 2.0 * t + phase * 3.0)).sin();
            (-off * off).exp() * puff * (rise * 7.0).min(1.0) * (1.0 - rise).powf(0.7)
        })
        .sum();
    (density.min(1.0), 0.2 + 0.7 * rise)
}

/// The cup and its steam as a `size` icon.
pub fn hot_coffee(key: impl Into<SharedString>, size: f32, tint: Hsla) -> impl IntoElement {
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .child(icons::icon(icons::COFFEE).size(px(size)).text_color(tint))
        .child(
            div()
                .absolute()
                .left_0()
                .top(px(TOP * size / BOX))
                .w(px(size))
                .h(px((RIM - TOP) * size / BOX))
                .child(Steam {
                    key: key.into(),
                    style: SteamStyle { size, tint },
                }),
        )
}

#[derive(Clone, Copy, PartialEq)]
struct SteamStyle {
    size: f32,
    tint: Hsla,
}

#[derive(IntoElement)]
struct Steam {
    key: SharedString,
    style: SteamStyle,
}

impl RenderOnce for Steam {
    fn render(self, window: &mut Window, cx: &mut gpui::App) -> impl IntoElement {
        let style = self.style;
        let view = window.with_global_id(self.key.into(), |id, window| {
            window.with_element_state(id, |previous: Option<Entity<SteamView>>, _| {
                let view = previous.unwrap_or_else(|| cx.new(|_| SteamView { style }));
                view.update(cx, |view, cx| {
                    if view.style != style {
                        view.style = style;
                        cx.notify();
                    }
                });
                (view.clone(), view)
            })
        });
        // Not `cached`: in a popover, which gpui draws after the view that owns
        // it, a cached view can reuse what it drew in a frame that is gone and
        // panic.
        view
    }
}

struct SteamView {
    style: SteamStyle,
}

impl Render for SteamView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let SteamStyle { size: icon, tint } = self.style;
        let t = motion::pulse_seconds(cx.entity_id(), cx)
            .map_or(STILL, |seconds| (seconds / LOOP_SECONDS).fract());
        gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                // One dither cell is one device pixel, on the device's grid.
                let scale = window.scale_factor();
                let snap = |at: gpui::Pixels| px((f32::from(at) * scale).round() / scale);
                let origin = point(snap(bounds.origin.x), snap(bounds.origin.y));
                let unit = icon * scale / BOX;
                let rows = ((RIM - TOP) * unit).ceil() as usize;
                for y in 0..rows {
                    for x in 0..(BOX * unit).ceil() as usize {
                        let (density, dither) =
                            steam((x as f32 + 0.5) / unit, TOP + (y as f32 + 0.5) / unit, t);
                        if density <= zuse_viewport::dither::threshold(x, y) * dither {
                            continue;
                        }
                        let at = origin + point(px(x as f32 / scale), px(y as f32 / scale));
                        let cell = size(px(1.0 / scale), px(1.0 / scale));
                        window.paint_quad(fill(
                            Bounds::new(at, cell),
                            tint.opacity((density * 1.15).min(1.0)),
                        ));
                    }
                }
            },
        )
        .size_full()
    }
}
