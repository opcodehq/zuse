//! Paint-time source-alpha feather. Resizing changes only GPU parameters, not
//! the image identity, pixels, atlas entry, or an asynchronous raster job.
use crate::settings::{NewThreadBackgroundAdjustment, WallpaperLook};
#[cfg(not(feature = "gpui-fast"))]
use gpui::ImageAlphaMask;
use gpui::{App, Bounds, Corners, Pixels, RenderImage, Window, div, point, prelude::*, px, size};
use std::{cell::Cell, rc::Rc, sync::Arc};

// Fast supports rectangular clips, not source-alpha shaders. Approximate
// the feather at half opacity and keep the reveal pass under the composer.
#[cfg(feature = "gpui-fast")]
#[derive(Clone, Copy)]
pub(crate) struct ImageAlphaMask {
    bottom: Pixels,
    cutout: Option<Bounds<Pixels>>,
}

pub(crate) const CUTOUT_REVEAL_OPACITY: f32 = 0.68;

pub(crate) type SurfaceBounds = Rc<Cell<Option<Bounds<Pixels>>>>;

#[derive(Clone, Copy)]
struct FittedGeometry {
    bounds: Bounds<Pixels>,
    width: f32,
    height: f32,
    overflow_x: f32,
    overflow_y: f32,
}

fn fitted_geometry(
    source_width: f32,
    source_height: f32,
    bounds: Bounds<Pixels>,
    adjustment: NewThreadBackgroundAdjustment,
) -> Option<FittedGeometry> {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    if width <= 0.0
        || height <= 0.0
        || !width.is_finite()
        || !height.is_finite()
        || source_width <= 0.0
        || source_height <= 0.0
        || !source_width.is_finite()
        || !source_height.is_finite()
    {
        return None;
    }

    let adjustment = adjustment.normalized();
    if let Some([left, top, crop_width, crop_height]) = adjustment.crop {
        let scale =
            (width / (source_width * crop_width)).max(height / (source_height * crop_height));
        let fitted_width = source_width * scale;
        let fitted_height = source_height * scale;
        let overflow_x = (fitted_width - width).max(0.0);
        let overflow_y = (fitted_height - height).max(0.0);
        return Some(FittedGeometry {
            bounds: Bounds::new(
                point(
                    bounds.left()
                        - px(((left + crop_width / 2.0) * fitted_width - width / 2.0)
                            .clamp(0.0, overflow_x)),
                    bounds.top()
                        - px(((top + crop_height / 2.0) * fitted_height - height / 2.0)
                            .clamp(0.0, overflow_y)),
                ),
                size(px(fitted_width), px(fitted_height)),
            ),
            width: fitted_width,
            height: fitted_height,
            overflow_x,
            overflow_y,
        });
    }
    let cover = (width / source_width).max(height / source_height);
    let fitted_width = (source_width * cover * adjustment.zoom).max(width);
    let fitted_height = (source_height * cover * adjustment.zoom).max(height);
    let overflow_x = (fitted_width - width).max(0.0);
    let overflow_y = (fitted_height - height).max(0.0);
    let fitted = Bounds::new(
        point(
            bounds.left() - px(overflow_x * adjustment.focal_x),
            bounds.top() - px(overflow_y * adjustment.focal_y),
        ),
        size(px(fitted_width), px(fitted_height)),
    );
    Some(FittedGeometry {
        bounds: fitted,
        width: fitted_width,
        height: fitted_height,
        overflow_x,
        overflow_y,
    })
}

fn source_geometry(
    source: &RenderImage,
    bounds: Bounds<Pixels>,
    adjustment: NewThreadBackgroundAdjustment,
) -> Option<FittedGeometry> {
    let source_size = source.size(0);
    fitted_geometry(
        source_size.width.0 as f32,
        source_size.height.0 as f32,
        bounds,
        adjustment,
    )
}

/// The region of the image the hero shows for `adjustment`, as a normalized
/// `[x, y, width, height]` rect in image space. The inverse of
/// [`adjustment_for_crop`]; both follow [`fitted_geometry`] exactly.
pub(crate) fn crop_for_adjustment(
    image: (f32, f32),
    hero: (f32, f32),
    adjustment: NewThreadBackgroundAdjustment,
) -> [f32; 4] {
    let hero_bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(hero.0), px(hero.1)));
    let adjustment = adjustment.normalized();
    let Some(geometry) = fitted_geometry(image.0, image.1, hero_bounds, adjustment) else {
        return [0.0, 0.0, 1.0, 1.0];
    };
    [
        f32::from(hero_bounds.left() - geometry.bounds.left()) / geometry.width,
        f32::from(hero_bounds.top() - geometry.bounds.top()) / geometry.height,
        hero.0 / geometry.width,
        hero.1 / geometry.height,
    ]
}

#[cfg(feature = "gpui-fast")]
fn mask(
    bounds: Bounds<Pixels>,
    composer: Bounds<Pixels>,
    cutout: bool,
    look: WallpaperLook,
) -> ImageAlphaMask {
    let height = f32::from(bounds.size.height);
    let padding = px(3.0 + (height * f32::from(look.soft_edge) / 100.0).clamp(1.0, 180.0) / 2.0);
    let bottom = bounds.bottom() - px(height * f32::from(look.bottom_fade) / 200.0);
    ImageAlphaMask {
        bottom,
        cutout: cutout.then(|| {
            Bounds::new(
                point(composer.left() - padding, composer.top() - padding),
                size(
                    composer.size.width + padding * 2.0,
                    (bottom - composer.top() + padding).max(px(0.0)),
                ),
            )
        }),
    }
}

#[cfg(not(feature = "gpui-fast"))]
fn mask(
    bounds: Bounds<Pixels>,
    composer: Bounds<Pixels>,
    cutout: bool,
    look: WallpaperLook,
) -> ImageAlphaMask {
    let height = f32::from(bounds.size.height);
    // Keep the cleared area open through the hero's bottom. A taller image
    // must not fade back in beneath the composer's rounded lower edge.
    let cleared = Bounds::new(
        composer.origin,
        size(
            composer.size.width,
            composer.bottom().max(bounds.bottom()) - composer.top(),
        ),
    );
    ImageAlphaMask {
        // The reveal pass has only the shared bottom fade. Its exclusion sits
        // below the image, so it fills the cutout without changing its shape.
        bounds: if cutout {
            cleared
        } else {
            Bounds::new(point(bounds.left(), bounds.bottom() + px(1.0)), bounds.size)
        },
        radius: if cutout {
            px(crate::composer::COMPOSER_RADIUS)
        } else {
            px(0.0)
        },
        feather: if cutout {
            px((height * f32::from(look.soft_edge) / 100.0).clamp(1.0, 180.0))
        } else {
            px(1.0)
        },
        clearance: if cutout { px(3.0) } else { px(0.0) },
        bottom_fade: (look.bottom_fade > 0).then(|| {
            (
                bounds.bottom(),
                px((height * f32::from(look.bottom_fade) / 100.0).max(1.0)),
            )
        }),
    }
}

#[cfg(feature = "gpui-fast")]
pub(crate) fn sample_mask(mask: ImageAlphaMask, point: gpui::Point<Pixels>) -> f32 {
    if point.y >= mask.bottom || mask.cutout.is_some_and(|cutout| cutout.contains(&point)) {
        0.0
    } else {
        1.0
    }
}

/// Match the shader's rounded cutout and bottom fade at one window position.
#[cfg(not(feature = "gpui-fast"))]
pub(crate) fn sample_mask(mask: ImageAlphaMask, point: gpui::Point<Pixels>) -> f32 {
    let width = f32::from(mask.bounds.size.width).max(0.0);
    let height = f32::from(mask.bounds.size.height).max(0.0);
    let radius = f32::from(mask.radius).clamp(0.0, width.min(height) * 0.5);
    let x = (f32::from(point.x - mask.bounds.left()) - width * 0.5).abs() - width * 0.5 + radius;
    let y = (f32::from(point.y - mask.bounds.top()) - height * 0.5).abs() - height * 0.5 + radius;
    let distance = x.max(0.0).hypot(y.max(0.0)) + x.max(y).min(0.0) - radius;
    let smooth = |value: f32| {
        let t = value.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let feather = f32::from(mask.feather);
    let mut alpha = if feather > 0.0 {
        smooth((distance - f32::from(mask.clearance)) / feather)
    } else {
        1.0
    };
    if let Some((bottom, fade)) = mask.bottom_fade {
        let fade = f32::from(fade);
        if fade > 0.0 {
            alpha = alpha.min(smooth(f32::from(bottom - point.y) / fade));
        }
    }
    alpha
}

pub(crate) fn artwork_masks(
    bounds: Bounds<Pixels>,
    composer: Bounds<Pixels>,
    look: WallpaperLook,
) -> [ImageAlphaMask; 2] {
    [
        mask(bounds, composer, false, look),
        mask(bounds, composer, true, look),
    ]
}

fn adjusted_image_paint(
    source: &RenderImage,
    bounds: Bounds<Pixels>,
    adjustment: NewThreadBackgroundAdjustment,
    corner_radii: Corners<Pixels>,
) -> Option<(Bounds<Pixels>, Bounds<Pixels>, Corners<Pixels>)> {
    let fitted = source_geometry(source, bounds, adjustment)?;
    Some((bounds, fitted.bounds, corner_radii))
}

fn paint_adjusted_with_mask(
    source: Arc<RenderImage>,
    bounds: Bounds<Pixels>,
    adjustment: NewThreadBackgroundAdjustment,
    corner_radii: Corners<Pixels>,
    mask: Option<ImageAlphaMask>,
    window: &mut Window,
    frame: usize,
) {
    let Some((visible, fitted, corner_radii)) =
        adjusted_image_paint(&source, bounds, adjustment, corner_radii)
    else {
        return;
    };
    #[cfg(feature = "gpui-fast")]
    {
        // Clip the full fitted image rather than refitting each strip: this
        // keeps the source coordinates and outer corner radii continuous.
        let mut paint = |left: Pixels, top: Pixels, right: Pixels, bottom: Pixels| {
            if right <= left || bottom <= top {
                return;
            }
            let bounds = Bounds::new(point(left, top), size(right - left, bottom - top));
            window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                let _ =
                    window.paint_image(visible, fitted, corner_radii, source.clone(), frame, false);
            });
        };
        let bottom = mask.map_or(visible.bottom(), |mask| mask.bottom);
        let (left, right, top) = (visible.left(), visible.right(), visible.top());
        if let Some(cutout) = mask.and_then(|mask| mask.cutout) {
            let split = cutout.top().max(top).min(bottom);
            paint(left, top, right, split);
            paint(left, split, cutout.left().min(right), bottom);
            paint(cutout.right().max(left), split, right, bottom);
        } else {
            paint(left, top, right, bottom);
        }
    }
    #[cfg(not(feature = "gpui-fast"))]
    let _ =
        window.paint_image_fitted_masked(visible, fitted, corner_radii, source, frame, false, mask);
}

/// The frame of an animated wallpaper due now, on one clock shared by every
/// painter so the hero and its previews stay in step. Stills, and reduced
/// motion, always show the first frame.
#[derive(Clone, Copy, Default)]
pub(crate) struct AnimationFrame {
    pub index: usize,
    next: Option<std::time::Instant>,
}

pub(crate) fn animation_frame(
    source: &RenderImage,
    animate: bool,
    now: std::time::Instant,
) -> AnimationFrame {
    let count = source.frame_count();
    if count <= 1 || !animate {
        return AnimationFrame::default();
    }
    let (index, wait) = frame_and_wait(frame_delays(source), clock_ms(now));
    AnimationFrame {
        index,
        next: Some(now + std::time::Duration::from_millis(wait)),
    }
}

impl AnimationFrame {
    fn request_next(self, window: &mut Window, cx: &App) {
        if let Some(due) = self.next {
            wake_at_next_frame(window, cx, due);
        }
    }
}

/// Each frame's display time in milliseconds.
pub(crate) fn frame_delays(source: &RenderImage) -> impl Iterator<Item = u64> + Clone + '_ {
    (0..source.frame_count()).map(|index| {
        let (numer, denom) = source.delay(index).numer_denom_ms();
        u64::from(numer) / u64::from(denom.max(1))
    })
}

/// Milliseconds on the clock every wallpaper animation shares.
fn clock_ms(now: std::time::Instant) -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    now.saturating_duration_since(*START.get_or_init(|| now))
        .as_millis() as u64
}

/// Redraw `window` once when the next frame is due, rather than every
/// display frame: a GIF frame often holds for 100ms or more. Several
/// painters in one window share a single pending wake-up.
fn wake_at_next_frame(window: &mut Window, cx: &App, due: std::time::Instant) {
    use std::{cell::RefCell, collections::HashMap, time::Duration, time::Instant};
    thread_local! {
        static PENDING: RefCell<HashMap<gpui::WindowId, Instant>> = RefCell::default();
    }
    let id = window.window_handle().window_id();
    let now = Instant::now();
    let due = due.max(now + Duration::from_millis(1));
    let scheduled = PENDING.with_borrow_mut(|pending| {
        let earlier = pending.get(&id).is_some_and(|at| *at > now && *at <= due);
        if !earlier {
            pending.insert(id, due);
        }
        earlier
    });
    if scheduled {
        return;
    }
    window
        .spawn(cx, async move |cx| {
            cx.background_executor()
                .timer(due.saturating_duration_since(Instant::now()))
                .await;
            let _ = cx.update(|window, _| window.refresh());
        })
        .detach();
}

/// The frame showing at `elapsed_ms`, and how long until the next one.
fn frame_and_wait(delays_ms: impl Iterator<Item = u64> + Clone, elapsed_ms: u64) -> (usize, u64) {
    let total = delays_ms.clone().sum::<u64>().max(1);
    let mut at = elapsed_ms % total;
    for (index, delay) in delays_ms.enumerate() {
        if at < delay {
            return (index, delay - at);
        }
        at -= delay;
    }
    (0, 1)
}

/// Paint the exact responsive crop used by the new-thread hero, without its
/// composer mask. Appearance uses this for a faithful adjustment preview.
pub(crate) fn paint_adjusted(
    source: Arc<RenderImage>,
    bounds: Bounds<Pixels>,
    adjustment: NewThreadBackgroundAdjustment,
    corner_radii: Corners<Pixels>,
    window: &mut Window,
    cx: &gpui::App,
) {
    let frame = animation_frame(&source, !cx.reduce_motion(), std::time::Instant::now());
    frame.request_next(window, cx);
    paint_adjusted_with_mask(
        source,
        bounds,
        adjustment,
        corner_radii,
        None,
        window,
        frame.index,
    );
}

/// All elements have finished prepaint before this reads the measured surface,
/// so the first visible frame uses the current composer, including on sidebar
/// resize and right-panel handoffs. Object-fit cropping is independent.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint(
    source: Arc<RenderImage>,
    bounds: Bounds<Pixels>,
    composer: Bounds<Pixels>,
    adjustment: NewThreadBackgroundAdjustment,
    cutout: bool,
    look: WallpaperLook,
    window: &mut Window,
    cx: &gpui::App,
) {
    let frame = animation_frame(&source, !cx.reduce_motion(), std::time::Instant::now());
    frame.request_next(window, cx);
    paint_adjusted_with_mask(
        source,
        bounds,
        adjustment,
        Default::default(),
        Some(mask(bounds, composer, cutout, look)),
        window,
        frame.index,
    );
}

/// gpui clips children to rectangles, so the artwork rounds its own corners
/// with `corner_radius` to sit inside a rounded surface.
pub(crate) fn artwork(
    image: Arc<RenderImage>,
    adjustment: NewThreadBackgroundAdjustment,
    look: WallpaperLook,
    composer_bounds: SurfaceBounds,
    opacity: f32,
    selected_frame: Option<AnimationFrame>,
    corner_radius: f32,
) -> gpui::Div {
    let shared_frame = Rc::new(Cell::new(AnimationFrame::default()));
    div()
        .size_full()
        .relative()
        .opacity(opacity * f32::from(look.opacity) / 100.0)
        .children(
            [false, true]
                .into_iter()
                .filter(move |_| opacity > 0.0 && look.opacity > 0)
                .map(|cutout| {
                    let image = image.clone();
                    let select_image = image.clone();
                    let composer_bounds = composer_bounds.clone();
                    let prepaint_frame = shared_frame.clone();
                    let paint_frame = shared_frame.clone();
                    div()
                        .absolute()
                        .inset_0()
                        .opacity(if cutout { 1.0 } else { CUTOUT_REVEAL_OPACITY })
                        .child(
                            gpui::canvas(
                                move |_, _, cx| {
                                    if !cutout {
                                        prepaint_frame.set(selected_frame.unwrap_or_else(|| {
                                            animation_frame(
                                                &select_image,
                                                !cx.reduce_motion(),
                                                std::time::Instant::now(),
                                            )
                                        }));
                                    }
                                },
                                move |bounds, _, window, cx| {
                                    let composer = composer_bounds.get().unwrap_or_else(|| {
                                        Bounds::new(
                                            point(bounds.left(), bounds.bottom() + px(200.0)),
                                            bounds.size,
                                        )
                                    });
                                    let frame = paint_frame.get();
                                    if !cutout {
                                        frame.request_next(window, cx);
                                    }
                                    paint_adjusted_with_mask(
                                        image.clone(),
                                        bounds,
                                        adjustment,
                                        Corners::all(px(corner_radius)),
                                        Some(mask(bounds, composer, cutout, look)),
                                        window,
                                        frame.index,
                                    );
                                },
                            )
                            .absolute()
                            .inset_0(),
                        )
                }),
        )
}
