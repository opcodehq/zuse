//! Profile pictures for Interns and the people working with them.
//!
//! The stepped outline and eye cutouts share a single filled path. A
//! change of mood blends over a few hundred milliseconds. A shared sampler
//! re-poses every live mascot thirty times a second and re-renders a view
//! only when one of its mascots' pixels actually changed, so a still screen
//! costs no paints. Mascots that stop being painted (scrolled away, hidden,
//! closed) drop out of the sampler. Under reduced motion mascots hold a still
//! pose that still shows their mood. People get a quiet monogram disc; an
//! unassigned slot is a dashed ring.
use base64::Engine as _;
use gpui::{prelude::*, *};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use zuse_protocol::presentation::intern_mascots::{self, Animator, Mascot, Mood, Pose};
use zuse_protocol::interns::{AVATAR_IMAGE_MAX_LEN, Intern, InternAvatar, avatar_image_ok};

mod surface;
use surface::Frame;
pub use surface::InternActivity;

/// Everything needed to draw one Intern: its mascot, which is also the
/// fallback, and the user's picture when it has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InternFace {
    pub avatar: InternAvatar,
    pub image: Option<SharedString>,
    /// What the Intern is doing, shown by its mascot.
    pub mood: Mood,
}

impl InternFace {
    pub fn mascot(avatar: InternAvatar) -> Self {
        Self {
            avatar,
            image: None,
            mood: Mood::Awake,
        }
    }

    pub fn of(intern: &Intern) -> Self {
        Self {
            avatar: intern
                .config
                .avatar
                .clone()
                .unwrap_or_else(|| intern_mascots::default_avatar(&intern.id)),
            image: intern.config.avatar_image.clone().map(SharedString::from),
            mood: Mood::Awake,
        }
    }

    pub fn with_mood(self, mood: Mood) -> Self {
        Self { mood, ..self }
    }
}

/// An Intern's mascot, `size` logical pixels across.
pub fn intern_avatar(avatar: &InternAvatar, size: f32) -> Div {
    intern_face(&InternFace::mascot(avatar.clone()), size)
}

/// An Intern's picture, `size` logical pixels across: its own image when it
/// has a readable one, otherwise its mascot.
pub fn intern_face(face: &InternFace, size: f32) -> Div {
    render_face(face, size, None)
}

pub fn active_intern_face(face: &InternFace, size: f32, activity: InternActivity) -> Div {
    render_face(face, size, Some(activity))
}

fn render_face(face: &InternFace, size: f32, activity: Option<InternActivity>) -> Div {
    let radius = px(size * 0.2);
    if activity.is_none()
        && let Some(image) = face.image.as_deref().and_then(decoded)
    {
        return div().size(px(size)).flex_none().child(
            img(image)
                .size(px(size))
                .rounded(radius)
                .object_fit(ObjectFit::Cover),
        );
    }
    let (mascot, color) = intern_mascots::resolve(&face.avatar);
    let body = color.body;
    let mood = face.mood;
    div().size(px(size)).flex_none().child(
        canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let frame = if cx.reduce_motion() {
                    match activity {
                        Some(activity) => Frame::activity(activity, None),
                        None => Frame::mood(mascot, mood, intern_mascots::still_pose(mood)),
                    }
                } else {
                    live_pose(mascot, mood, activity, size, bounds, window, cx)
                };
                frame.paint(
                    mascot,
                    body,
                    if mood == Mood::Offline { 0.5 } else { 1. },
                    bounds,
                    window,
                );
            },
        )
        .size(px(size)),
    )
}

/// Remember the pictures of these Interns, so surfaces that only know a
/// Intern's id (a message's sender line) can show its picture too.
pub fn remember_interns<'a>(interns: impl IntoIterator<Item = &'a Intern>) {
    KNOWN.with_borrow_mut(|known| {
        for intern in interns {
            match &intern.config.avatar_image {
                Some(image) => {
                    known.insert(intern.id.clone(), SharedString::from(image.clone()));
                }
                None => {
                    known.remove(&intern.id);
                }
            }
        }
    });
}

/// The face for an Intern known by id, preferring its remembered picture.
pub fn known_face(intern_id: &str, avatar: &InternAvatar) -> InternFace {
    InternFace {
        avatar: avatar.clone(),
        image: KNOWN.with_borrow(|known| known.get(intern_id).cloned()),
        mood: Mood::Awake,
    }
}

/// Largest picture accepted before decoding.
const UPLOAD_MAX_BYTES: usize = 25 * 1024 * 1024;
/// Side of the stored square: sharp at 64 logical pixels on a 2x screen.
pub const AVATAR_IMAGE_SIDE: u32 = 128;

/// Turn an uploaded picture into a stored avatar: centre-cropped to a square,
/// scaled down to [`AVATAR_IMAGE_SIDE`], and encoded as a small PNG, or as a
/// JPEG when a photo would make the PNG too large. Returns a `data:` URL.
pub fn prepare_image(bytes: &[u8]) -> Result<String, &'static str> {
    if bytes.len() > UPLOAD_MAX_BYTES {
        return Err("That image is too large. Pick one under 25 MB.");
    }
    let source = image::load_from_memory(bytes)
        .map_err(|_| "Zuse couldn't read that image. Try a PNG or JPEG.")?;
    let (width, height) = (source.width(), source.height());
    let side = width.min(height);
    if side == 0 {
        return Err("That image is empty.");
    }
    let square = source.crop_imm((width - side) / 2, (height - side) / 2, side, side);
    let target = side.min(AVATAR_IMAGE_SIDE);
    let square = if side > target {
        square.resize_exact(target, target, image::imageops::FilterType::Lanczos3)
    } else {
        square
    };
    let url = |mime: &str, data: &[u8]| {
        format!(
            "data:{mime};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(data)
        )
    };
    let mut png = Vec::new();
    square
        .to_rgba8()
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|_| "Zuse couldn't prepare that image.")?;
    let png = url("image/png", &png);
    // Pictures with transparency or flat colour stay PNG; photos are far
    // smaller as JPEG.
    if png.len() <= AVATAR_IMAGE_MAX_LEN / 2 {
        return Ok(png);
    }
    let rgb = image::DynamicImage::ImageRgba8(flatten(square.to_rgba8())).to_rgb8();
    for quality in [88, 75, 60, 45] {
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, quality)
            .encode_image(&rgb)
            .map_err(|_| "Zuse couldn't prepare that image.")?;
        let jpeg = url("image/jpeg", &jpeg);
        if avatar_image_ok(&jpeg) {
            return Ok(jpeg);
        }
    }
    if avatar_image_ok(&png) {
        Ok(png)
    } else {
        Err("That image is too detailed to use as a picture.")
    }
}

/// Composite transparent pixels over the dark avatar tile, since JPEG has
/// no alpha.
fn flatten(mut rgba: image::RgbaImage) -> image::RgbaImage {
    for pixel in rgba.pixels_mut() {
        let alpha = f32::from(pixel[3]) / 255.;
        for (channel, back) in pixel.0.iter_mut().take(3).zip([0x14u8, 0x14, 0x14]) {
            *channel = (f32::from(*channel) * alpha + f32::from(back) * (1. - alpha)).round() as u8;
        }
        pixel[3] = 255;
    }
    rgba
}

thread_local! {
    static KNOWN: RefCell<HashMap<String, SharedString>> = RefCell::new(HashMap::new());
    static DECODED: RefCell<HashMap<u64, Option<Arc<Image>>>> = RefCell::new(HashMap::new());
}

/// The picture behind a stored `data:` URL, decoded once per distinct value.
fn decoded(url: &str) -> Option<Arc<Image>> {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut hasher);
    let key = hasher.finish();
    DECODED.with_borrow_mut(|cache| {
        if let Some(image) = cache.get(&key) {
            return image.clone();
        }
        // A handful of Interns is normal; never let edits grow this forever.
        if cache.len() >= 64 {
            cache.clear();
        }
        let image = decode_url(url).map(Arc::new);
        cache.insert(key, image.clone());
        image
    })
}

fn decode_url(url: &str) -> Option<Image> {
    if !avatar_image_ok(url) {
        return None;
    }
    let (format, data) = if let Some(data) = url.strip_prefix("data:image/png;base64,") {
        (ImageFormat::Png, data)
    } else {
        (
            ImageFormat::Jpeg,
            url.strip_prefix("data:image/jpeg;base64,")?,
        )
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    Some(Image::from_bytes(format, bytes))
}

/// How far the pointer must be, in logical pixels, for a full turn.
const LOOK_REACH: f32 = 360.;
/// How often live mascots are re-posed: thirty times a second.
const SAMPLE: Duration = Duration::from_millis(33);
/// A view that was asked to repaint and didn't is no longer showing the
/// mascot; forget it after this long.
const GONE_AFTER: Duration = Duration::from_millis(400);
/// Mascots painted this close together belong to the same frame.
const SAME_FRAME: Duration = Duration::from_millis(100);

/// One mascot on screen, keyed by its view and where it sits.
struct Live {
    view: EntityId,
    window: AnyWindowHandle,
    centre: Point<Pixels>,
    mascot: &'static Mascot,
    animator: Animator,
    activity: Option<InternActivity>,
    began: u64,
    previous: Option<Frame>,
    /// Smoothed look targets: the eyes lead, the head follows.
    eyes: (f32, f32),
    head: (f32, f32),
    sampled: Instant,
    /// When it was last painted.
    painted: Instant,
    drawn: Option<Frame>,
    asked: Option<Instant>,
}

#[derive(Default)]
struct Motion {
    epoch: Option<Instant>,
    live: HashMap<(EntityId, u64), Live>,
    /// When each view last painted any mascot. A view that paints again
    /// without one of its mascots no longer shows it: quiet mascots never
    /// ask for a repaint, so this is how they leave the sampler.
    views: HashMap<EntityId, Instant>,
    running: bool,
    /// A stand-in pointer for visual fixtures, in window coordinates.
    pointer: Option<Point<Pixels>>,
}

/// Make every mascot look at `at` instead of the real pointer, for fixtures
/// that record the animation without moving anyone's mouse.
#[doc(hidden)]
pub fn fixture_point_at(at: Option<Point<Pixels>>, cx: &mut App) {
    cx.default_global::<Motion>().pointer = at;
}

impl Global for Motion {}

fn now_ms(motion: &mut Motion) -> u64 {
    motion
        .epoch
        .get_or_insert_with(Instant::now)
        .elapsed()
        .as_millis() as u64
}

fn digest(value: impl std::hash::Hash) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault};
    BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default().hash_one(value)
}

fn pose_of(live: &Live, ms: u64) -> Frame {
    match live.activity {
        Some(activity) => {
            let seconds = ms.saturating_sub(live.began) as f32 / 1000.;
            let target = Frame::activity(activity, Some(seconds));
            match live.previous {
                Some(from) if seconds < 0.24 => from.transition(target, seconds / 0.24),
                _ => target,
            }
        }
        None => Frame::mood(
            live.mascot,
            live.animator.mood(),
            live.animator.pose(live.mascot, ms, live.eyes, live.head),
        ),
    }
}

/// Pose a mascot being painted, registering it with the sampler.
fn live_pose(
    mascot: &'static Mascot,
    mood: Mood,
    activity: Option<InternActivity>,
    size: f32,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Frame {
    let view = window.current_view();
    let centre = bounds.center();
    let slot = digest((
        mascot.id,
        size.to_bits(),
        f32::from(centre.x).round() as i32,
        f32::from(centre.y).round() as i32,
    ));
    let window_handle = window.window_handle();
    let motion = cx.default_global::<Motion>();
    let ms = now_ms(motion);
    let live = motion.live.entry((view, slot)).or_insert_with(|| Live {
        view,
        window: window_handle,
        centre,
        mascot,
        animator: Animator::new(mood),
        activity,
        began: ms,
        previous: None,
        eyes: (0., 0.),
        head: (0., 0.),
        sampled: Instant::now(),
        painted: Instant::now(),
        drawn: None,
        asked: None,
    });
    if live.activity != activity {
        live.previous = live.drawn;
        live.activity = activity;
        live.began = ms;
    }

    live.asked = None;
    live.painted = Instant::now();
    let painted = live.painted;
    // A new mood blends in from the pose on screen; the same mood again is
    // a no-op, so re-renders never restart anything.
    live.animator.set(mascot, mood, ms, live.eyes, live.head);
    let pose = pose_of(live, ms);
    live.drawn = Some(pose);
    motion.views.insert(view, painted);
    if !motion.running {
        motion.running = true;
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(SAMPLE).await;
                if !cx.update(sample) {
                    break;
                }
            }
        })
        .detach();
    }
    pose
}

/// Re-pose every live mascot; ask a view to repaint only when one of its
/// mascots would draw differently. Returns whether to keep sampling.
fn sample(cx: &mut App) -> bool {
    if cx.reduce_motion() {
        // Repaint once more so every mascot settles into its still pose
        // instead of freezing mid-gesture.
        let motion = cx.default_global::<Motion>();
        let mut views: Vec<EntityId> = motion.live.drain().map(|(_, live)| live.view).collect();
        motion.views.clear();
        motion.running = false;
        views.sort_unstable();
        views.dedup();
        for view in views {
            cx.notify(view);
        }
        return false;
    }
    // Where the pointer is in each window holding a mascot.
    let windows: Vec<AnyWindowHandle> = {
        let motion = cx.default_global::<Motion>();
        let mut windows: Vec<_> = motion.live.values().map(|l| l.window).collect();
        windows.dedup();
        windows
    };
    let stand_in = cx.default_global::<Motion>().pointer;
    let mut pointers = HashMap::new();
    for handle in windows {
        if let Some(at) = stand_in {
            pointers.insert(handle.window_id(), Some(Some(at)));
            continue;
        }
        let pointer = handle
            .update(cx, |_, window, _| {
                window.is_window_active().then(|| window.mouse_position())
            })
            .ok();
        pointers.insert(handle.window_id(), pointer);
    }
    let motion = cx.default_global::<Motion>();
    let ms = now_ms(motion);
    let now = Instant::now();
    let mut repaint = Vec::new();
    let views = &motion.views;
    motion.live.retain(|_, live| {
        let Some(pointer) = pointers.get(&live.window.window_id()).copied().flatten() else {
            // The window closed.
            return false;
        };
        if live.asked.is_some_and(|at| now - at > GONE_AFTER) {
            return false;
        }
        if views
            .get(&live.view)
            .is_some_and(|at| *at > live.painted + SAME_FRAME)
        {
            return false;
        }
        let target = match pointer {
            Some(at) => (
                (f32::from(at.x - live.centre.x) / LOOK_REACH).clamp(-1., 1.),
                (f32::from(at.y - live.centre.y) / LOOK_REACH).clamp(-1., 1.),
            ),
            // An inactive window's mascots drift back to facing forward.
            None => (0., 0.),
        };
        let dt = (now - live.sampled).as_secs_f32().min(0.064) * 1000.;
        live.sampled = now;
        let ease = |from: (f32, f32), ms: f32| {
            let k = 1. - (-dt / ms).exp();
            (
                from.0 + (target.0 - from.0) * k,
                from.1 + (target.1 - from.1) * k,
            )
        };
        live.eyes = ease(live.eyes, intern_mascots::EYES_FOLLOW_MS);
        live.head = ease(live.head, intern_mascots::HEAD_FOLLOW_MS);
        if live.asked.is_none() && Some(pose_of(live, ms)) != live.drawn {
            live.asked = Some(now);
            repaint.push(live.view);
        }
        true
    });
    let shown: std::collections::HashSet<EntityId> = motion.live.values().map(|l| l.view).collect();
    motion.views.retain(|view, _| shown.contains(view));
    let keep = !motion.live.is_empty();
    motion.running = keep;
    repaint.sort_unstable();
    repaint.dedup();
    for view in repaint {
        cx.notify(view);
    }
    keep
}

/// A person: their first initial on a neutral disc.
pub fn person_avatar(name: &str, size: f32) -> Div {
    let initial = name
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect::<String>())
        .unwrap_or_else(|| "?".into());
    div()
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(rgb(0x3a3a3a))
        .text_color(rgb(0xe8e8e8))
        .text_size(px((size * 0.5).max(7.)))
        .line_height(px(size))
        .font_weight(FontWeight::SEMIBOLD)
        .child(initial)
}

/// The empty assignee slot.
pub fn unassigned_avatar(size: f32) -> Div {
    div()
        .size(px(size))
        .flex_none()
        .rounded_full()
        .border_1()
        .border_dashed()
        .border_color(rgb(0x5a5a5a))
}
