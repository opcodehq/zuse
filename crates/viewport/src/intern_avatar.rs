//! Profile pictures for Interns and the people working with them.
//!
//! Each mascot is painted as the flat filled outlines the shared engine in
//! `zuse_protocol` draws. A shared sampler re-poses every live mascot thirty
//! times a second and re-renders a view only when one of its mascots actually
//! changed, so a still screen costs no paints. Mascots that stop being painted
//! (scrolled away, hidden, closed) drop out of the sampler. Under reduced
//! motion mascots hold a still pose that still shows what they are doing.
//! People get a quiet monogram disc; an unassigned slot is a dashed ring.
use base64::Engine as _;
use gpui::{prelude::*, *};
use std::cell::RefCell;
use std::collections::HashMap;
use std::panic::Location;
use std::sync::Arc;
use std::time::{Duration, Instant};
use zuse_protocol::interns::{AVATAR_IMAGE_MAX_LEN, Intern, InternAvatar, avatar_image_ok};
use zuse_protocol::presentation::intern_mascots::{
    self, Act, Animator, Mascot, MascotStyle, Mood, Pose, SIDE, Step,
};

/// What a running turn is doing, shown in place of the mood.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InternActivity {
    Thinking,
    Stream,
    Read,
    Search,
    WebSearch,
    Edit,
    Write,
    Command,
    Build,
    Delegate,
    Fetch,
    Wait,
    Other,
}

impl From<InternActivity> for Act {
    fn from(activity: InternActivity) -> Self {
        use InternActivity as A;
        match activity {
            A::Thinking => Act::Thinking,
            A::Stream => Act::Replying,
            A::Read => Act::Reading,
            A::Search | A::WebSearch | A::Fetch => Act::Searching,
            A::Edit | A::Write | A::Other => Act::Editing,
            A::Command => Act::Command,
            A::Build => Act::Building,
            A::Delegate => Act::Delegating,
            A::Wait => Act::Waiting,
        }
    }
}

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
    /// This face on a surface in its own color.
    pub fn on_own_color(self) -> Self {
        Self {
            mood: self.mood.on_own_color(),
            ..self
        }
    }

    pub fn mascot(avatar: InternAvatar) -> Self {
        Self {
            avatar,
            image: None,
            mood: Mood::Awake,
        }
    }

    pub fn of(intern: &Intern) -> Self {
        Self {
            avatar: intern_mascots::avatar_of(intern),
            image: intern.config.avatar_image.clone().map(SharedString::from),
            mood: Mood::Awake,
        }
    }

    pub fn with_mood(self, mood: Mood) -> Self {
        Self { mood, ..self }
    }
}

/// An Intern's mascot, `size` logical pixels across.
#[track_caller]
pub fn intern_avatar(avatar: &InternAvatar, size: f32) -> Div {
    intern_face(&InternFace::mascot(avatar.clone()), size)
}

/// An Intern's picture, `size` logical pixels across: its own image when it
/// has a readable one, otherwise its mascot.
#[track_caller]
pub fn intern_face(face: &InternFace, size: f32) -> Div {
    render_face(face, size, None)
}

#[track_caller]
pub fn active_intern_face(face: &InternFace, size: f32, activity: InternActivity) -> Div {
    render_face(face, size, Some(activity))
}

/// Whether the Intern shows its own readable picture instead of its mascot.
pub fn has_picture(face: &InternFace) -> bool {
    face.image.as_deref().and_then(decoded).is_some()
}

/// The Intern's own picture as a disc, for a page that opens with it.
pub fn round_picture(face: &InternFace, size: f32) -> Div {
    div()
        .size(px(size))
        .flex_none()
        .children(face.image.as_deref().and_then(decoded).map(|image| {
            img(image)
                .size(px(size))
                .rounded(px(size / 2.))
                .object_fit(ObjectFit::Cover)
        }))
}

#[track_caller]
fn render_face(face: &InternFace, size: f32, activity: Option<InternActivity>) -> Div {
    let caller = Location::caller();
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
    let act = activity.map_or(Act::from(face.mood), Act::from);
    div().size(px(size)).flex_none().child(
        canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let pose = if cx.reduce_motion() {
                    intern_mascots::still_pose(mascot, act)
                } else {
                    live_pose(mascot, act, size, caller, bounds, window, cx)
                };
                paint(&pose, body, mascot_style(cx), bounds, window);
            },
        )
        .size(px(size)),
    )
}

struct Style(MascotStyle);
impl Global for Style {}

/// How mascots are drawn in this app.
pub fn mascot_style(cx: &App) -> MascotStyle {
    cx.try_global::<Style>()
        .map_or_else(Default::default, |s| s.0)
}

pub fn set_mascot_style(style: MascotStyle, cx: &mut App) {
    cx.set_global(Style(style));
    cx.refresh_windows();
}

fn paint(pose: &Pose, body: u32, style: MascotStyle, bounds: Bounds<Pixels>, window: &mut Window) {
    let unit = f32::from(bounds.size.width.min(bounds.size.height)) / SIDE as f32;
    let centre = bounds.center();
    let at = |(x, y): (f64, f64)| {
        point(
            centre.x + px(x as f32 * unit),
            centre.y + px(y as f32 * unit),
        )
    };
    let layers = intern_mascots::draw(pose, body);
    let layers: Vec<_> = match style {
        MascotStyle::Flat => layers,
        MascotStyle::Solid => layers.into_iter().flat_map(|l| l.shaded()).collect(),
    };
    for layer in layers {
        // Strokes are outlines that can cross themselves on tight curves.
        let solid = PathStyle::Fill(FillOptions::non_zero());
        let mut path = PathBuilder::fill().with_style(solid);
        for step in layer.steps() {
            match step {
                Step::Move(p) => path.move_to(at(p)),
                Step::Line(p) => path.line_to(at(p)),
                Step::Curve(a, b, p) => path.cubic_bezier_to(at(p), at(a), at(b)),
            }
        }
        path.close();
        if let Ok(path) = path.build() {
            let alpha = (layer.alpha * 255.).round() as u32;
            window.paint_path(path, rgba((layer.color << 8) | alpha));
        }
    }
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
/// A mascot painted longer ago than this was painted in an earlier frame.
const EARLIER_FRAME: Duration = Duration::from_millis(6);

/// One mascot on screen, keyed by its view, its place and where it sits.
#[derive(Clone)]
struct Live {
    view: EntityId,
    /// The elements around it and the code that shows it: the same when it
    /// moves, different for another face of the same Intern.
    place: u64,
    window: AnyWindowHandle,
    centre: Point<Pixels>,
    mascot: &'static Mascot,
    size: f32,
    animator: Animator,
    /// Smoothed look targets: the eyes lead, the head follows.
    eyes: (f64, f64),
    head: (f64, f64),
    sampled: Instant,
    /// When it was last painted.
    painted: Instant,
    drawn: Option<Pose>,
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

fn seconds(motion: &mut Motion) -> f64 {
    let epoch = motion.epoch.get_or_insert_with(Instant::now);
    epoch.elapsed().as_secs_f64()
}

fn digest(value: impl std::hash::Hash) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault};
    BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default().hash_one(value)
}

/// Pose a mascot being painted, registering it with the sampler.
fn live_pose(
    mascot: &'static Mascot,
    act: Act,
    size: f32,
    caller: &'static Location<'static>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Pose {
    let view = window.current_view();
    let centre = bounds.center();
    let place = window.with_global_id("intern-face".into(), |id, _| digest((id, caller)));
    let slot = digest((
        place,
        mascot.id,
        size.to_bits(),
        f32::from(centre.x).round() as i32,
        f32::from(centre.y).round() as i32,
    ));
    let window_handle = window.window_handle();
    let motion = cx.default_global::<Motion>();
    let now = seconds(motion);
    let painted = Instant::now();
    let key = (view, slot);
    if !motion.live.contains_key(&key) {
        // One that moved, as when a reply grows above it, carries on. So does
        // one that takes over from another, as when a tool finishes and the
        // Intern thinks again. It copies: the other may still be on screen,
        // and the sampler forgets it if not.
        let before = motion
            .live
            .values()
            .filter(|live| {
                live.view == view
                    && live.mascot.id == mascot.id
                    && live.size == size
                    && painted - live.painted > EARLIER_FRAME
            })
            .max_by_key(|live| (live.place == place, live.painted));
        let live = match before {
            Some(live) => Live {
                centre,
                place,
                ..live.clone()
            },
            None => Live {
                view,
                place,
                window: window_handle,
                centre,
                mascot,
                size,
                animator: Animator::new(mascot, act, now),
                eyes: (0., 0.),
                head: (0., 0.),
                sampled: painted,
                painted,
                drawn: None,
                asked: None,
            },
        };
        motion.live.insert(key, live);
    }
    let live = motion.live.get_mut(&key).expect("just added");
    live.asked = None;
    live.painted = painted;
    // A new act starts from the pose on screen; the same act again is a
    // no-op, so re-renders never restart anything.
    live.animator.set(act, now, live.eyes, live.head);
    let pose = live.animator.pose(now, live.eyes, live.head);
    live.drawn = Some(pose.clone());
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
    let clock = seconds(motion);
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
                f64::from(f32::from(at.x - live.centre.x) / LOOK_REACH).clamp(-1., 1.),
                f64::from(f32::from(at.y - live.centre.y) / LOOK_REACH).clamp(-1., 1.),
            ),
            // An inactive window's mascots drift back to facing forward.
            None => (0., 0.),
        };
        let dt = (now - live.sampled).as_secs_f64().min(0.064) * 1000.;
        live.sampled = now;
        let ease = |from: (f64, f64), ms: f32| {
            let k = 1. - (-dt / f64::from(ms)).exp();
            // Arrive, rather than creep closer forever and never hold still.
            let toward = |from: f64, to: f64| {
                if (to - from).abs() < 0.002 {
                    to
                } else {
                    from + (to - from) * k
                }
            };
            (toward(from.0, target.0), toward(from.1, target.1))
        };
        live.eyes = ease(live.eyes, intern_mascots::EYES_FOLLOW_MS);
        live.head = ease(live.head, intern_mascots::HEAD_FOLLOW_MS);
        let pose = live.animator.pose(clock, live.eyes, live.head);
        if live.asked.is_none() && Some(pose) != live.drawn {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;

    /// Faces of one Intern: an id, how far down it sits, and what it does.
    struct Faces(Vec<(&'static str, f32, InternActivity)>);

    impl Render for Faces {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let face = InternFace::mascot(intern_mascots::default_avatar("one"));
            div()
                .size_full()
                .children(self.0.iter().map(|&(id, top, activity)| {
                    div()
                        .id(id)
                        .absolute()
                        .top(px(top))
                        .child(active_intern_face(&face, 22., activity))
                }))
        }
    }

    /// Paints `faces` in a later frame, and returns the animation each shows.
    fn show(
        faces: &[(&'static str, f32, InternActivity)],
        view: &Entity<Faces>,
        cx: &mut VisualTestContext,
    ) -> Vec<String> {
        std::thread::sleep(EARLIER_FRAME * 2);
        view.update(cx, |view, cx| {
            view.0 = faces.to_vec();
            cx.notify();
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let motion = cx.default_global::<Motion>();
            faces
                .iter()
                .map(|(_, top, _)| {
                    let live = motion
                        .live
                        .values()
                        .filter(|live| live.centre.y == px(top + 11.))
                        .max_by_key(|live| live.painted)
                        .expect("painted");
                    format!("{:?}", live.animator)
                })
                .collect()
        })
    }

    #[gpui::test]
    fn a_face_that_moves_keeps_its_own_animation(cx: &mut TestAppContext) {
        use InternActivity::{Command, Read, Thinking};
        let (view, cx) = cx.add_window_view(|_, _| Faces(Vec::new()));
        show(&[("a", 0., Thinking), ("b", 100., Thinking)], &view, cx);
        let before = show(&[("a", 0., Read), ("b", 100., Command)], &view, cx);
        assert_ne!(before[0], before[1]);
        // Painted first or last, and even where the other one was.
        for (a, b) in [(0., 130.), (40., 130.), (130., 170.), (170., 130.)] {
            let after = show(&[("a", a, Read), ("b", b, Command)], &view, cx);
            assert_eq!(before, after, "a at {a}, b at {b}");
            let after = show(&[("b", b, Command), ("a", a, Read)], &view, cx);
            assert_eq!([&before[1], &before[0]], [&after[0], &after[1]]);
        }
    }

    #[gpui::test]
    fn a_face_that_takes_over_carries_on(cx: &mut TestAppContext) {
        use InternActivity::{Read, Thinking};
        let (view, cx) = cx.add_window_view(|_, _| Faces(Vec::new()));
        let before = show(&[("tool", 0., Read)], &view, cx);
        // While both show, the first one keeps its own.
        let both = show(&[("line", 60., Read), ("tool", 0., Read)], &view, cx);
        assert_eq!(before[0], both[1]);
        let after = show(&[("line", 60., Thinking)], &view, cx);
        assert!(after[0].contains("from: Some"), "{}", after[0]);
    }
}
