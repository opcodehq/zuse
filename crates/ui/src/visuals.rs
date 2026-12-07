//! Agent visuals: Luau scripts an agent shows inline in its reply through
//! Zuse's `show_visual` MCP tool (charts, tables, dashboards, simulations,
//! 3D views).
//!
//! A script returns a tree of `ui.*` nodes ([`zuse_visual`]), and this module
//! renders it with the same GPUI elements, type scale, and theme as the
//! transcript around it. Nothing foreign is hosted: a visual scrolls, clips,
//! fades under the glass composer, and takes the pointer exactly like a
//! markdown table, on every platform. Controls call the script's handlers,
//! which change its state, and the view renders again. Canvases and scenes
//! run their draw functions at paint time and are painted as GPUI paths and
//! shaped text in theme colors.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::AppContext as _;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Bounds, Context, Entity, EventEmitter, FontStyle, FontWeight, Hsla,
    InteractiveElement, IntoElement, MouseButton, MouseMoveEvent, ParentElement, PathBuilder,
    Pixels, Point, Render, SharedString, StatefulInteractiveElement, Styled, StyledText, Task,
    TextAlign, TextRun, Window, canvas, div, point, px,
};
use zuse_visual::{
    Align, ChartKind, DrawCmd, HandlerArg, HandlerId, Justify, Node, NodeKind, Token,
};

use crate::attachments::ReadFailure;
use crate::markdown::render::LinkUi;
use crate::state::{AppState, EngineHandle};
use crate::theme::Theme;

/// The visual's tree changed shape; the transcript remeasures its row.
pub struct VisualLayoutChanged;

#[derive(Clone, Debug, PartialEq)]
enum Load {
    Loading,
    /// No connection to the computer holding the files yet (a cloud chat
    /// painted from history before its computer wakes): loads on connect.
    Waiting,
    Ready,
    /// `retry` offers another read (the files may come back); a script that
    /// fails to run doesn't.
    Failed {
        message: SharedString,
        retry: bool,
    },
}

/// Where a visual's files live: the chat's app state (for its engine and
/// device ids) and the devices that may hold them.
pub struct VisualSource {
    pub state: Entity<AppState>,
    /// The script, `…-visual.luau`; its assets sit beside it.
    pub path: String,
    /// The device that published it (empty when the transcript doesn't say).
    pub publisher: String,
    /// Where else to look: the chat's device, this one.
    pub fallbacks: Vec<String>,
}

/// Unreachable files are read again after these delays before the frame
/// offers a manual retry (a relay reconnecting, a computer waking).
const RETRY_DELAYS: [std::time::Duration; 3] = [
    std::time::Duration::from_secs(2),
    std::time::Duration::from_secs(5),
    std::time::Duration::from_secs(15),
];

/// The read targets for a visual's devices, publisher first: this device's
/// files are read directly, others through the relay. The connected engine
/// itself is always a candidate (a device id not probed yet is this one).
fn read_targets(
    publisher: &str,
    fallbacks: &[String],
    local_device_id: Option<&str>,
) -> Vec<Option<String>> {
    let mut targets: Vec<Option<String>> = Vec::new();
    let candidates = std::iter::once(publisher)
        .chain(fallbacks.iter().map(String::as_str))
        .filter(|device| !device.is_empty())
        .map(|device| (local_device_id != Some(device)).then(|| device.to_owned()))
        .chain(std::iter::once(None));
    for target in candidates {
        if !targets.contains(&target) {
            targets.push(target);
        }
    }
    targets
}

/// Read a visual's script and assets from the first target that has them.
/// `Missing` only when the known publisher (the first target) or every
/// target says the file is gone; otherwise worth another try.
async fn read_visual_files(
    engine: &EngineHandle,
    executor: &gpui::BackgroundExecutor,
    targets: &[Option<String>],
    publisher_known: bool,
    path: &str,
) -> Result<(String, zuse_visual::Assets), ReadFailure> {
    let read = |target: Option<String>, path: String| async move {
        crate::attachments::try_read_attachment_bytes(
            engine,
            executor,
            target.as_deref(),
            &path,
            None,
        )
        .await
        .map(|(_, _, bytes)| bytes)
    };
    let mut failures = Vec::with_capacity(targets.len());
    for target in targets {
        let files = async {
            let script = String::from_utf8(read(target.clone(), path.to_owned()).await?)
                .map_err(|_| ReadFailure::Refused)?;
            // Its files sit beside it, listed in `{id}-assets.json`. A visual
            // without any has none (older engines refuse the read instead of
            // saying it's missing); a listed file must arrive.
            let mut files = HashMap::new();
            let Some(stem) = path.strip_suffix("-visual.luau") else {
                return Ok((script, files));
            };
            let names = match read(target.clone(), format!("{stem}-assets.json")).await {
                Ok(bytes) => serde_json::from_slice::<Vec<String>>(&bytes)
                    .map_err(|_| ReadFailure::Refused)?,
                Err(ReadFailure::Missing | ReadFailure::Refused) => Vec::new(),
                Err(ReadFailure::Unreachable) => return Err(ReadFailure::Unreachable),
            };
            for name in names
                .into_iter()
                .filter(|name| zuse_visual::assets::valid_name(name))
                .take(zuse_visual::assets::MAX_ASSETS)
            {
                let bytes = read(target.clone(), format!("{stem}-asset-{name}")).await?;
                files.insert(name, Arc::<[u8]>::from(bytes));
            }
            Ok((script, files))
        };
        match files.await {
            Ok((script, files)) => return Ok((script, zuse_visual::Assets::new(files))),
            Err(failure) => failures.push(failure),
        }
    }
    let gone = |failure: Option<&ReadFailure>| failure == Some(&ReadFailure::Missing);
    let missing = (publisher_known && gone(failures.first()))
        || (!failures.is_empty() && failures.iter().all(|failure| gone(Some(failure))));
    Err(if missing {
        ReadFailure::Missing
    } else {
        ReadFailure::Unreachable
    })
}

/// One inline visual in a transcript.
pub struct VisualFrame {
    id: SharedString,
    title: SharedString,
    load: Load,
    runtime: Option<Rc<RefCell<zuse_visual::Visual>>>,
    tree: Option<Rc<Node>>,
    /// Bumped on every render of the tree: draw caches key on it.
    generation: u64,
    /// The latest handler or draw failure; the last good tree stays up.
    error: Option<SharedString>,
    link_ui: Option<LinkUi>,
    local: Rc<RefCell<Local>>,
    started: Instant,
    source: VisualSource,
    /// The connection the current or last read went through.
    engine: Option<EngineHandle>,
    /// Automatic re-reads since the last success or manual retry.
    attempts: usize,
    /// The read in flight, and the wait before the next automatic one.
    read_task: Option<Task<()>>,
    retry_task: Option<Task<()>>,
    /// `ui.image` assets, decoded once per script with their pixel size;
    /// `None` for one that isn't a displayable image.
    images: HashMap<String, Option<(Arc<gpui::Image>, u32, u32)>>,
    /// The reader clicked the asleep placeholder to wake the computer.
    wake_requested: bool,
    _watch: gpui::Subscription,
}

impl EventEmitter<VisualLayoutChanged> for VisualFrame {}

#[cfg(feature = "browser-fixture")]
impl VisualFrame {
    /// A frame running `script` with `assets` directly, without reading
    /// files through a connection: native visual QA.
    pub fn fixture(
        script: &str,
        assets: zuse_visual::Assets,
        state: Entity<AppState>,
        cx: &mut Context<Self>,
    ) -> Self {
        let watch = cx.observe(&state, |_, _, _| {});
        let mut frame = Self {
            id: "fixture#v:1".into(),
            title: "Visual".into(),
            load: Load::Loading,
            runtime: None,
            tree: None,
            generation: 0,
            error: None,
            link_ui: None,
            local: Rc::default(),
            started: Instant::now(),
            source: VisualSource {
                state,
                path: String::new(),
                publisher: String::new(),
                fallbacks: Vec::new(),
            },
            engine: None,
            attempts: 0,
            read_task: None,
            retry_task: None,
            images: HashMap::new(),
            wake_requested: false,
            _watch: watch,
        };
        frame.start(script, assets, cx);
        frame
    }

    /// A cloud chat's visual whose computer is asleep, before it loads.
    pub fn fixture_asleep(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        state.update(cx, |state, _| state.hosted_on_cloud_computer = true);
        let source = VisualSource {
            state,
            path: "/data/uploads/v_1-visual.luau".into(),
            publisher: "computer".into(),
            fallbacks: Vec::new(),
        };
        Self::new("fixture#v:1".into(), "Visual".into(), source, cx)
    }
}

impl VisualFrame {
    /// Drop the `ui.image` assets this frame decoded, from gpui's asset
    /// cache and every window's sprite atlas too. Another frame showing the
    /// same bytes decodes them again on its next paint.
    fn evict_decoded_images(&mut self, cx: &mut App) {
        for (image, _, _) in self.images.drain().filter_map(|(_, decoded)| decoded) {
            gpui::ImageSource::Image(image).evict(None, cx);
        }
    }
}

/// An asset `ui.image` can show, ready for `img`, with its pixel size.
fn decode_image(bytes: &[u8]) -> Option<(Arc<gpui::Image>, u32, u32)> {
    let (width, height) = zuse_visual::image::displayable_dimensions(bytes).ok()?;
    let format = match ::image::guess_format(bytes).ok()? {
        ::image::ImageFormat::Jpeg => gpui::ImageFormat::Jpeg,
        ::image::ImageFormat::WebP => gpui::ImageFormat::Webp,
        _ => gpui::ImageFormat::Png,
    };
    Some((
        Arc::new(gpui::Image::from_bytes(format, bytes.to_vec())),
        width,
        height,
    ))
}

/// View-local state the script doesn't own, keyed by node key or tree path.
#[derive(Default)]
struct Local {
    /// The pointer over a canvas, chart, or scene, in window coordinates.
    pointers: HashMap<SharedString, Point<Pixels>>,
    pressed: Option<SharedString>,
    /// Where the pointer went down on a shader, while it's held (iMouse.zw).
    presses: HashMap<SharedString, Point<Pixels>>,
    /// Where each chart's plot was painted, for hover hit-testing.
    charts: HashMap<SharedString, ChartGeometry>,
    cameras: HashMap<SharedString, Orbit>,
    canvases: HashMap<SharedString, CanvasCache>,
    scenes: HashMap<SharedString, SceneCache>,
    shaders: HashMap<SharedString, ShaderCache>,
    draw_error: Option<String>,
}

/// A shader's newest finished frame, and the next one in the works. Frames
/// render on a background thread; the view shows the newest one meanwhile.
#[derive(Default)]
struct ShaderCache {
    /// The newest frame and the uniforms it was drawn with.
    shown: Option<(zuse_visual::shader::ShaderUniforms, Arc<gpui::RenderImage>)>,
    /// Frames started, and the wall time the last one was started at.
    frame: u32,
    last_time: f64,
    /// Buffers carried between frames (feedback, simulations); away on the
    /// render thread while a frame renders.
    gpu: Option<zuse_visual_gpu::ShaderState>,
    rendering: bool,
}

struct CanvasCache {
    generation: u64,
    size: (f32, f32),
    pointer: Option<(f32, f32, bool)>,
    commands: Rc<Vec<DrawCmd>>,
}

/// A scene's drawing, its newest finished image, and the next one in the
/// works (rendered on a background thread, like shaders).
struct SceneCache {
    generation: u64,
    /// Bumped with every new drawing, so an image of an older one is stale.
    drawing: u64,
    scene: Arc<zuse_visual::Scene>,
    /// The newest image, and what it was rendered for.
    image: Option<(RasterKey, SceneImage)>,
    /// How long the last supersampled software render took: cheap scenes
    /// stay supersampled while the camera moves.
    final_cost: Option<std::time::Duration>,
    /// GPU targets kept between frames; away while a frame renders.
    gpu: Option<zuse_visual_gpu::SceneState>,
    rendering: bool,
}

/// What a scene image depends on besides the geometry.
#[derive(Clone, Copy, PartialEq)]
struct RasterKey {
    yaw: f32,
    pitch: f32,
    zoom: f32,
    size: (f32, f32),
    pixel_scale: f32,
    quality: zuse_visual::Quality,
    palette: u64,
    drawing: u64,
}

#[derive(Clone)]
struct SceneImage {
    image: Arc<gpui::RenderImage>,
    hints: Arc<Vec<([f32; 2], f32, String)>>,
    labels: Arc<Vec<zuse_visual::RasterLabel>>,
}

/// A rendered frame as an image GPUI can paint (off the main thread).
fn render_image(width: u32, height: u32, bgra: Vec<u8>) -> Option<Arc<gpui::RenderImage>> {
    let buffer = image::RgbaImage::from_raw(width, height, bgra)?;
    Some(Arc::new(gpui::RenderImage::new([image::Frame::new(
        buffer,
    )])))
}

#[derive(Clone, Copy)]
struct Orbit {
    yaw: f32,
    pitch: f32,
    /// Where the turntable started turning from `yaw`.
    spin_epoch: Instant,
    drag: Option<(Point<Pixels>, f32, f32)>,
}

#[derive(Clone, Copy, Default)]
struct ChartGeometry {
    plot: Bounds<Pixels>,
}

/// The drag payload for scene orbits and sliders: which node is dragging.
#[derive(Clone)]
struct VisualDrag(SharedString);

struct DragGhost;

impl Render for DragGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

impl VisualFrame {
    pub fn new(
        id: SharedString,
        title: String,
        source: VisualSource,
        cx: &mut Context<Self>,
    ) -> Self {
        // Its drawings leave every window's sprite atlas with it.
        cx.on_release(|this, cx| {
            let images = this.local.borrow_mut().prune(None);
            free_images(images, cx);
            this.evict_decoded_images(cx);
        })
        .detach();
        // A frame made before its computer connected (or across a
        // reconnect) reads its files once a connection is there; it never
        // keeps a failure from a connection that's gone.
        let watch = cx.observe(&source.state, |this, state, cx| {
            let engine = state.read(cx).engine().cloned();
            if this.wants_reload(engine.as_ref()) {
                this.attempts = 0;
                this.begin_load(cx);
            } else if this.load == Load::Waiting {
                // The asleep/connecting wording follows the computer.
                cx.notify();
            }
        });
        let mut frame = Self {
            id,
            title: title.into(),
            load: Load::Loading,
            runtime: None,
            tree: None,
            generation: 0,
            error: None,
            link_ui: None,
            local: Rc::default(),
            started: Instant::now(),
            source,
            engine: None,
            attempts: 0,
            read_task: None,
            retry_task: None,
            images: HashMap::new(),
            wake_requested: false,
            _watch: watch,
        };
        frame.begin_load(cx);
        frame
    }

    /// Whether a connection that differs from the last read's should read
    /// the files again (the frame hasn't rendered them yet).
    fn wants_reload(&self, engine: Option<&EngineHandle>) -> bool {
        let Some(engine) = engine else {
            return false;
        };
        let unloaded = match &self.load {
            Load::Waiting => true,
            Load::Failed { retry, .. } => *retry,
            // A read through a connection that's gone never lands.
            Load::Loading => true,
            Load::Ready => false,
        };
        unloaded
            && self
                .engine
                .as_ref()
                .is_none_or(|last| !last.same_connection(engine))
    }

    /// Read the script and its assets through the chat's current connection.
    fn begin_load(&mut self, cx: &mut Context<Self>) {
        self.retry_task = None;
        let source = &self.source;
        let state = source.state.read(cx);
        let Some(engine) = state.engine().cloned() else {
            self.engine = None;
            self.read_task = None;
            self.load = Load::Waiting;
            cx.notify();
            return;
        };
        let targets = read_targets(
            &source.publisher,
            &source.fallbacks,
            state.local_device_id.as_deref(),
        );
        let publisher_known = !source.publisher.is_empty();
        let path = source.path.clone();
        self.engine = Some(engine.clone());
        self.load = Load::Loading;
        cx.notify();
        self.read_task = Some(cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let read =
                read_visual_files(&engine, &executor, &targets, publisher_known, &path).await;
            let _ = this.update(cx, |this, cx| {
                this.read_task = None;
                this.files_read(read, cx);
            });
        }));
    }

    fn files_read(
        &mut self,
        read: Result<(String, zuse_visual::Assets), ReadFailure>,
        cx: &mut Context<Self>,
    ) {
        match read {
            Ok((script, assets)) => {
                self.attempts = 0;
                self.start(&script, assets, cx);
            }
            Err(ReadFailure::Missing) => {
                self.load = Load::Failed {
                    message: "Visual expired".into(),
                    retry: true,
                };
                cx.notify();
            }
            Err(ReadFailure::Refused | ReadFailure::Unreachable) => {
                match RETRY_DELAYS.get(self.attempts) {
                    Some(delay) => {
                        let delay = *delay;
                        self.attempts += 1;
                        self.retry_task = Some(cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(delay).await;
                            let _ = this.update(cx, |this, cx| {
                                this.begin_load(cx);
                            });
                        }));
                    }
                    None => {
                        self.load = Load::Failed {
                            message: "Visual unavailable".into(),
                            retry: true,
                        };
                        cx.notify();
                    }
                }
            }
        }
    }

    /// The reader asked to try again.
    fn retry(&mut self, cx: &mut Context<Self>) {
        self.attempts = 0;
        self.begin_load(cx);
    }

    pub fn set_link_ui(&mut self, link_ui: Option<LinkUi>) {
        self.link_ui = link_ui;
    }

    /// Run a script's setup and first render (the engine already ran the
    /// same script before publishing it, so failures here are rare).
    fn start(&mut self, script: &str, assets: zuse_visual::Assets, cx: &mut Context<Self>) {
        // The row id ends with the part's visual id, which the engine
        // seeded its check with: the reader sees the same random data.
        let visual_id = self.id.rsplit('#').next().unwrap_or(&self.id);
        let seed = zuse_visual::seed_for(visual_id);
        match zuse_visual::Visual::load(script, seed) {
            Ok(visual) => {
                let visual = visual.with_assets(assets);
                self.evict_decoded_images(cx);
                self.wake_requested = false;
                self.runtime = Some(Rc::new(RefCell::new(visual)));
                self.load = Load::Ready;
                self.rerender(cx);
            }
            Err(error) => {
                tracing::warn!(visual = %self.id, %error, "visual script failed to load");
                self.load = Load::Failed {
                    message: format!("Visual failed: {error}").into(),
                    retry: false,
                };
                cx.notify();
            }
        }
    }

    fn rerender(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.runtime.clone() else {
            return;
        };
        let rendered = runtime.borrow_mut().render();
        match rendered {
            Ok(tree) => {
                let changed = self.tree.as_deref() != Some(&tree);
                if changed {
                    // Nodes that left the tree take their drawings with them.
                    let mut keep = std::collections::HashSet::new();
                    Self::node_keys(&tree, &self.id, &mut keep);
                    let images = self.local.borrow_mut().prune(Some(&keep));
                    free_images(images, cx);
                }
                self.tree = Some(Rc::new(tree));
                self.generation += 1;
                self.error = None;
                if changed {
                    cx.emit(VisualLayoutChanged);
                }
            }
            Err(error) => self.fail(error, cx),
        }
        cx.notify();
    }

    fn fail(&mut self, error: zuse_visual::VisualError, cx: &mut Context<Self>) {
        tracing::warn!(visual = %self.id, %error, "visual script error");
        self.error = Some(error.message.into());
        cx.emit(VisualLayoutChanged);
        cx.notify();
    }

    fn dispatch(&mut self, handler: HandlerId, arg: HandlerArg, cx: &mut Context<Self>) {
        let Some(runtime) = self.runtime.clone() else {
            return;
        };
        let called = runtime.borrow_mut().call(handler, arg);
        match called {
            Ok(()) => self.rerender(cx),
            Err(error) => self.fail(error, cx),
        }
    }

    fn open_link(&self, url: &str, window: &mut Window, cx: &mut App) {
        crate::markdown::render::activate_link(
            crate::markdown::links::LinkTarget::new(url, url),
            crate::markdown::links::LinkAction::Primary,
            self.link_ui.as_ref(),
            window,
            cx,
        );
    }

    fn element_id(&self, path: &str) -> SharedString {
        format!("{}:{path}", self.id).into()
    }

    fn time(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }
}

// ---- colors and type ------------------------------------------------------

/// Categorical chart colors: the theme's accent, then the five fixed hues
/// that sit farthest from it, so no two series read alike whatever the
/// accent. Solid, deeper on light and brighter on dark, so they hold on
/// glass and opaque surfaces alike.
fn chart_series(theme: &Theme) -> [Hsla; 6] {
    // (hue in turns, light tone, dark tone): teal, amber, rose, violet, lime, sky.
    const FIXED: [(f32, u32, u32); 6] = [
        (0.486, 0x0d9488, 0x2dd4bf),
        (0.106, 0xd97706, 0xfbbf24),
        (0.964, 0xe11d48, 0xfb7185),
        (0.728, 0x7c3aed, 0xa78bfa),
        (0.236, 0x65a30d, 0xa3e635),
        (0.553, 0x0284c7, 0x38bdf8),
    ];
    let accent = theme.accent_strong;
    let distance = |hue: f32| {
        let d = (hue - accent.h).rem_euclid(1.0);
        d.min(1.0 - d)
    };
    // A grey accent has no hue to collide with; drop the last fixed color.
    let closest = if accent.s < 0.15 {
        FIXED.len() - 1
    } else {
        (0..FIXED.len())
            .min_by(|a, b| distance(FIXED[*a].0).total_cmp(&distance(FIXED[*b].0)))
            .unwrap_or(0)
    };
    let light = theme.appearance.is_light();
    let mut out = [accent; 6];
    for (slot, (_, (_, l, d))) in FIXED
        .iter()
        .enumerate()
        .filter(|(ix, _)| *ix != closest)
        .enumerate()
    {
        out[slot + 1] = gpui::rgb(if light { *l } else { *d }).into();
    }
    out
}

/// Theme colors for one paint, resolved once.
#[derive(Clone)]
struct Palette {
    text: Hsla,
    muted: Hsla,
    faint: Hsla,
    accent: Hsla,
    on_accent: Hsla,
    success: Hsla,
    warning: Hsla,
    danger: Hsla,
    border: Hsla,
    chart: [Hsla; 6],
}

impl Palette {
    fn new(theme: &Theme) -> Self {
        Self {
            text: theme.text,
            muted: theme.text_muted,
            faint: theme.text_faint,
            accent: theme.accent,
            on_accent: theme.on_accent,
            success: theme.success,
            warning: theme.warning,
            danger: theme.danger,
            border: theme.border,
            chart: chart_series(theme),
        }
    }

    fn token(&self, token: Token) -> Hsla {
        match token {
            Token::Text => self.text,
            Token::Muted => self.muted,
            Token::Faint => self.faint,
            Token::Accent => self.accent,
            Token::OnAccent => self.on_accent,
            Token::Success => self.success,
            Token::Warning => self.warning,
            Token::Danger => self.danger,
            Token::Border => self.border,
            Token::Chart(i) => self.chart[usize::from(i) % 6],
            Token::Rgb(rgb) => gpui::rgb(rgb).into(),
        }
    }

    fn color(&self, color: zuse_visual::Color) -> Hsla {
        let mut out = self.token(color.token);
        if let Some((other, t)) = color.mix {
            out = mix_rgb(out, self.token(other), t);
        }
        out.a *= color.alpha;
        out
    }
}

/// Blend in RGB, so a ramp between two hues doesn't swing through a third.
fn mix_rgb(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let (a, b) = (a.to_rgb(), b.to_rgb());
    let lerp = |x: f32, y: f32| x + (y - x) * t;
    gpui::Rgba {
        r: lerp(a.r, b.r),
        g: lerp(a.g, b.g),
        b: lerp(a.b, b.b),
        a: lerp(a.a, b.a),
    }
    .into()
}

fn weight(weight: zuse_visual::Weight) -> FontWeight {
    match weight {
        zuse_visual::Weight::Regular => FontWeight::NORMAL,
        zuse_visual::Weight::Medium => FontWeight::MEDIUM,
        zuse_visual::Weight::Semibold => FontWeight::SEMIBOLD,
        zuse_visual::Weight::Bold => FontWeight::BOLD,
    }
}

/// Visuals set figures in tabular numerals, so columns of numbers align.
fn ui_font(theme: &Theme, mono: bool, w: FontWeight, italic: bool) -> gpui::Font {
    let mut font = gpui::font(if mono {
        theme.font_mono.clone()
    } else {
        theme.font_sans.clone()
    });
    font.weight = w;
    if italic {
        font.style = FontStyle::Italic;
    }
    font.features = gpui::FontFeatures(Arc::new(vec![("tnum".into(), 1)]));
    font
}

fn rems(size: zuse_visual::TextSize) -> (gpui::Rems, gpui::Rems) {
    let (size, line_height) = size.metrics();
    (
        crate::typography::ui_rems(size),
        crate::typography::ui_rems(line_height),
    )
}

/// A text size in window pixels at the reader's interface size.
fn text_px(size: zuse_visual::TextSize, window: &Window) -> (Pixels, Pixels) {
    let (size, line_height) = rems(size);
    (
        size.to_pixels(window.rem_size()),
        line_height.to_pixels(window.rem_size()),
    )
}

// ---- rendering ------------------------------------------------------------

impl Render for VisualFrame {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let body = match (&self.load, self.tree.clone()) {
            (Load::Failed { message, retry }, _) => {
                let line = status_line(message.clone(), theme.text_muted);
                if *retry {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(line)
                        .child(
                            div()
                                .id(self.element_id("retry"))
                                .text_size(crate::typography::text_xs())
                                .line_height(crate::typography::ui_rems(18.0))
                                .text_color(theme.accent)
                                .cursor_pointer()
                                .role(gpui::Role::Button)
                                .aria_label(SharedString::from("Retry visual"))
                                .child("Retry")
                                .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                        )
                        .into_any_element()
                } else {
                    line
                }
            }
            (Load::Waiting, _) if self.source.state.read(cx).cloud_computer_asleep() => {
                self.asleep_placeholder(&theme, cx)
            }
            (Load::Waiting, _) => status_line("Loading visual…".into(), theme.text_faint),
            (Load::Ready, Some(tree)) => {
                let palette = Palette::new(&theme);
                let root = self.id.to_string();
                self.node(&tree, &root, &theme, &palette, window, cx)
            }
            _ => status_line("Loading visual…".into(), theme.text_faint),
        };
        let error = self
            .error
            .clone()
            .or_else(|| self.local.borrow().draw_error.clone().map(Into::into));
        div()
            .id(self.element_id("frame"))
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .role(gpui::Role::Group)
            .aria_label(self.title.clone())
            .child(body)
            .when_some(error, |el, error| {
                el.child(status_line(
                    format!("Visual error: {error}").into(),
                    theme.danger,
                ))
            })
    }
}

impl VisualFrame {
    /// Stands in for a visual while its cloud computer sleeps: a quiet,
    /// disabled tile that wakes the computer when clicked. The visual loads
    /// as soon as the computer connects.
    fn asleep_placeholder(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let state = self.source.state.read(cx);
        let failure = state.cloud_computer.failure.clone();
        let waking = self.wake_requested && failure.is_none();
        let label: SharedString = match (&failure, waking) {
            (Some(failure), _) => format!("{failure} Click to try again.").into(),
            (None, true) if state.cloud_computer.online() => "Connecting to the computer…".into(),
            (None, true) => "Waking the computer…".into(),
            (None, false) => "Computer is asleep · Click to wake and show this visual".into(),
        };
        div()
            .id(self.element_id("asleep"))
            .debug_selector(|| "visual-asleep".into())
            .w_full()
            .h(px(180.0))
            .rounded(px(8.0))
            .bg(theme.glass_hover())
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .role(gpui::Role::Button)
            .aria_label(label.clone())
            .when(!waking, |el| {
                el.tab_index(0)
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.glass_hover().opacity(1.0)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.wake_requested = true;
                        this.source
                            .state
                            .update(cx, |state, cx| state.request_cloud_wake(cx));
                        cx.notify();
                    }))
            })
            .child(
                crate::icons::icon(crate::icons::GALLERY)
                    .size(px(22.0))
                    .text_color(theme.text_faint),
            )
            .child(
                div()
                    .px(px(16.0))
                    .text_center()
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child(label),
            )
            .into_any_element()
    }
}

fn status_line(message: SharedString, color: Hsla) -> AnyElement {
    div()
        .text_size(crate::typography::text_xs())
        .line_height(crate::typography::ui_rems(18.0))
        .text_color(color)
        .child(message)
        .into_any_element()
}

impl Local {
    /// Forget the drawings of nodes not in `keep` (all of them, without
    /// one), returning their images to free.
    fn prune(
        &mut self,
        keep: Option<&std::collections::HashSet<SharedString>>,
    ) -> Vec<Arc<gpui::RenderImage>> {
        let kept = |key: &SharedString| keep.is_some_and(|keep| keep.contains(key));
        let mut images = Vec::new();
        self.shaders.retain(|key, cache| {
            kept(key) || {
                images.extend(cache.shown.as_ref().map(|(_, image)| image.clone()));
                false
            }
        });
        self.scenes.retain(|key, cache| {
            kept(key) || {
                images.extend(cache.image.as_ref().map(|(_, image)| image.image.clone()));
                false
            }
        });
        self.canvases.retain(|key, _| kept(key));
        self.cameras.retain(|key, _| kept(key));
        images
    }
}

fn free_images(images: Vec<Arc<gpui::RenderImage>>, cx: &mut App) {
    if !images.is_empty() {
        cx.defer(move |cx| {
            for image in images {
                cx.drop_image(image, None);
            }
        });
    }
}

impl VisualFrame {
    /// Every node's key, as [`VisualFrame::node`] walks the tree from `path`.
    fn node_keys(node: &Node, path: &str, out: &mut std::collections::HashSet<SharedString>) {
        out.insert(Self::key(node, path));
        let children: &[Node] = match &node.kind {
            NodeKind::Stack(stack) => &stack.children,
            NodeKind::Grid { children, .. } => children,
            NodeKind::Table(table) => {
                for (r, row) in table.rows.iter().enumerate() {
                    for (c, cell) in row.iter().enumerate() {
                        Self::node_keys(cell, &format!("{path}.{r}.{c}"), out);
                    }
                }
                &[]
            }
            _ => &[],
        };
        for (ix, child) in children.iter().enumerate() {
            Self::node_keys(child, &format!("{path}.{ix}"), out);
        }
    }

    fn key(node: &Node, path: &str) -> SharedString {
        match &node.key {
            Some(key) => format!("key:{key}").into(),
            None => path.to_owned().into(),
        }
    }

    fn node(
        &mut self,
        node: &Node,
        path: &str,
        theme: &Theme,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = Self::key(node, path);
        match &node.kind {
            NodeKind::Stack(stack) => self.stack(stack, path, theme, palette, window, cx),
            NodeKind::Grid {
                columns,
                gap,
                children,
            } => {
                let mut grid = div().w_full().grid().grid_cols(*columns).gap(px(*gap));
                for (ix, child) in children.iter().enumerate() {
                    let child_path = format!("{path}.{ix}");
                    grid = grid.child(div().min_w_0().child(self.node(
                        child,
                        &child_path,
                        theme,
                        palette,
                        window,
                        cx,
                    )));
                }
                grid.into_any_element()
            }
            NodeKind::Text(text) => text_element(text, theme, palette),
            NodeKind::Rule => div()
                .h(px(1.0))
                .w_full()
                .bg(theme.border)
                .into_any_element(),
            NodeKind::Space(size) => div().flex_none().size(px(*size)).into_any_element(),
            NodeKind::Stat {
                value,
                label,
                delta,
                tone,
            } => stat(value, label, delta.as_deref(), *tone, theme, palette),
            NodeKind::Table(table) => self.table(table, path, theme, palette, window, cx),
            NodeKind::Chart(chart) => self.chart(chart, key, theme, palette, cx),
            NodeKind::Canvas(canvas) => self.canvas(canvas, key, cx),
            NodeKind::Scene(scene) => self.scene(scene, key, cx),
            NodeKind::Shader(shader) => self.shader(shader, key, cx),
            NodeKind::Button {
                label,
                on_click,
                primary,
            } => {
                let handler = *on_click;
                crate::settings::widgets::action_button(
                    theme,
                    if *primary {
                        crate::settings::widgets::ActionTone::Solid
                    } else {
                        crate::settings::widgets::ActionTone::Filled
                    },
                )
                .flex_none()
                .id(self.element_id(path))
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(label.clone()))
                .child(label.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.dispatch(handler, HandlerArg::None, cx);
                }))
                .into_any_element()
            }
            NodeKind::Tabs {
                options,
                value,
                on_change,
            } => {
                let reduced = cx.reduce_motion();
                let mut row = div().flex().flex_row().flex_wrap().gap(px(2.0));
                for (ix, option) in options.iter().enumerate() {
                    let selected = option == value;
                    let tab_key = format!("{}-tab-{ix}", self.element_id(path));
                    let t = crate::settings::widgets::tab_selection_t(
                        window,
                        tab_key.clone(),
                        selected,
                        reduced,
                    );
                    let (handler, option_value) = (*on_change, option.clone());
                    row = row.child(
                        crate::settings::widgets::section_tab(
                            theme,
                            selected,
                            t,
                            SharedString::from(tab_key.clone()),
                            format!("{tab_key}-hover"),
                        )
                        .cursor_pointer()
                        .role(gpui::Role::Tab)
                        .aria_label(SharedString::from(option.clone()))
                        .child(option.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.dispatch(handler, HandlerArg::Text(option_value.clone()), cx);
                        })),
                    );
                }
                row.into_any_element()
            }
            NodeKind::Toggle {
                label,
                value,
                on_change,
            } => {
                let (handler, next) = (*on_change, !*value);
                div()
                    .id(self.element_id(path))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .cursor_pointer()
                    .role(gpui::Role::Switch)
                    .aria_label(SharedString::from(label.clone()))
                    .child(crate::settings::widgets::toggle_switch(
                        theme,
                        *value,
                        self.element_id(path),
                    ))
                    .child(
                        div()
                            .text_size(crate::typography::text_md())
                            .line_height(crate::typography::ui_rems(22.0))
                            .text_color(theme.text)
                            .child(label.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.dispatch(handler, HandlerArg::Bool(next), cx);
                    }))
                    .into_any_element()
            }
            NodeKind::Slider {
                label,
                value,
                min,
                max,
                step,
                on_change,
                format,
            } => self.slider(
                SliderSpec {
                    label: label.clone(),
                    value: *value,
                    min: *min,
                    max: *max,
                    step: *step,
                    handler: *on_change,
                    shown: format.format(*value),
                },
                key,
                theme,
                cx,
            ),
            NodeKind::Link { label, url } => {
                let url = url.clone();
                div()
                    .id(self.element_id(path))
                    .text_size(crate::typography::text_md())
                    .line_height(crate::typography::ui_rems(22.0))
                    .text_color(theme.accent)
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .role(gpui::Role::Link)
                    .child(label.clone())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.open_link(&url, window, cx);
                    }))
                    .into_any_element()
            }
            NodeKind::Image { asset, alt, height } => {
                self.image(asset, alt.as_deref(), *height, theme)
            }
        }
    }

    /// An image asset at its own proportions: as wide as the column allows,
    /// never wider than its pixels or taller than `height`.
    fn image(
        &mut self,
        asset: &str,
        alt: Option<&str>,
        height: Option<f32>,
        theme: &Theme,
    ) -> AnyElement {
        let runtime = self.runtime.clone();
        let decoded = self
            .images
            .entry(asset.to_owned())
            .or_insert_with(|| decode_image(&runtime?.borrow().assets().get(asset)?))
            .clone();
        let Some((image, width, pixel_height)) = decoded else {
            return div()
                .text_size(crate::typography::text_sm())
                .text_color(theme.text_muted)
                .child(format!("Couldn't show {asset}"))
                .into_any_element();
        };
        let aspect = width as f32 / pixel_height as f32;
        let tallest = height.unwrap_or(zuse_visual::MAX_HEIGHT);
        let widest = (width as f32).min(tallest * aspect);
        div()
            .w_full()
            .max_w(px(widest))
            .id(SharedString::from(format!("visual-image-{asset}")))
            .role(gpui::Role::Image)
            .when_some(alt, |el, alt| el.aria_label(alt.to_owned()))
            .child(
                // The box takes the proportions and the image fills it:
                // `img` alone falls back to its pixel height whenever its
                // width is relative to the column.
                div()
                    .relative()
                    .w_full()
                    .aspect_ratio(aspect)
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    .child(gpui::img(image).absolute().inset_0().size_full()),
            )
            .into_any_element()
    }

    fn stack(
        &mut self,
        stack: &zuse_visual::Stack,
        path: &str,
        theme: &Theme,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let horizontal = stack.axis == zuse_visual::Axis::Horizontal;
        let mut el = div().flex().gap(px(stack.gap));
        el = if horizontal {
            el.flex_row().when(stack.wrap, |el| el.flex_wrap())
        } else {
            el.flex_col().w_full()
        };
        el = match stack.align {
            Align::Start if horizontal => el.items_start(),
            Align::Start => el,
            Align::Center => el.items_center(),
            Align::End => el.items_end(),
        };
        el = match stack.justify {
            Justify::Start => el,
            Justify::Center => el.justify_center(),
            Justify::End => el.justify_end(),
            Justify::Between => el.justify_between(),
        };
        if horizontal {
            el = el.w_full();
        }
        for (ix, child) in stack.children.iter().enumerate() {
            let child_path = format!("{path}.{ix}");
            let rendered = self.node(child, &child_path, theme, palette, window, cx);
            // Nodes with no natural width (a slider's track, a plot) fill a
            // row's spare width unless the script sized them.
            let fluid = matches!(
                child.kind,
                NodeKind::Slider { .. }
                    | NodeKind::Chart(_)
                    | NodeKind::Canvas(_)
                    | NodeKind::Scene(_)
                    | NodeKind::Table(_)
                    | NodeKind::Image { .. }
                    | NodeKind::Rule
            );
            let mut wrapper = div().min_w_0();
            wrapper = match (child.width, child.grow) {
                (Some(width), _) => wrapper.flex_none().w(px(width)),
                (None, true) => wrapper.flex_1(),
                (None, false) if horizontal && fluid => wrapper.flex_1(),
                (None, false) if horizontal => wrapper.flex_shrink(1.0),
                (None, false) => wrapper,
            };
            el = el.child(wrapper.child(rendered));
        }
        if stack.on_click.is_none() && !stack.hover {
            return el.into_any_element();
        }
        let hover = theme.glass_hover();
        let mut el = el
            .id(self.element_id(path))
            .rounded(px(6.0))
            .when(stack.hover || stack.on_click.is_some(), |el| {
                el.hover(move |s| s.bg(hover))
            });
        if let Some(handler) = stack.on_click {
            el = el
                .cursor_pointer()
                .role(gpui::Role::Button)
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.dispatch(handler, HandlerArg::None, cx);
                }));
        }
        el.into_any_element()
    }

    /// The markdown table's frameless treatment: a bold header and hairlines
    /// between rows, no outer box or fills.
    fn table(
        &mut self,
        table: &zuse_visual::TableNode,
        path: &str,
        theme: &Theme,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::markdown::render::{TABLE_CELL_PADDING, TABLE_HEADER_WEIGHT, table_hairline};
        let columns = table
            .columns
            .len()
            .max(table.rows.iter().map(Vec::len).max().unwrap_or(0));
        let cell = |align: Align, width: Option<f32>| {
            let cell = div()
                .min_w_0()
                .px(px(TABLE_CELL_PADDING))
                .py(px(8.0))
                .flex()
                .flex_row();
            let cell = match width {
                Some(width) => cell.flex_none().w(px(width)),
                None => cell.flex_1().flex_basis(px(0.0)),
            };
            match align {
                Align::Start => cell,
                Align::Center => cell.justify_center(),
                Align::End => cell.justify_end(),
            }
        };
        let column = |c: usize| table.columns.get(c).cloned().unwrap_or_default();
        let mut el = div().flex().flex_col().w_full();
        if table.columns.iter().any(|c| !c.label.is_empty()) {
            let mut header = div().flex().flex_row();
            for c in 0..columns {
                let column = column(c);
                header = header.child(
                    cell(column.align, column.width).child(
                        div()
                            .text_size(crate::typography::text_md())
                            .line_height(crate::typography::ui_rems(22.0))
                            .font_weight(TABLE_HEADER_WEIGHT)
                            .text_color(theme.text)
                            .child(column.label.clone()),
                    ),
                );
            }
            el = el.child(header);
        }
        let hover = theme.glass_hover();
        for (r, row) in table.rows.iter().enumerate() {
            if r > 0 || !table.columns.is_empty() {
                el = el.child(div().flex_none().h(px(1.0)).w_full().bg(table_hairline()));
            }
            let mut row_el = div()
                .id(self.element_id(&format!("{path}.r{r}")))
                .flex()
                .flex_row()
                .when(table.hover, |el| el.hover(move |s| s.bg(hover)));
            for c in 0..columns {
                let column = column(c);
                let content = match row.get(c) {
                    Some(node) => {
                        let child_path = format!("{path}.{r}.{c}");
                        self.node(node, &child_path, theme, palette, window, cx)
                    }
                    None => gpui::Empty.into_any_element(),
                };
                row_el = row_el.child(cell(column.align, column.width).child(content));
            }
            el = el.child(row_el);
        }
        el.into_any_element()
    }
}

fn text_element(text: &zuse_visual::Text, theme: &Theme, palette: &Palette) -> AnyElement {
    let (size, line_height) = rems(text.size);
    let base_color = text.color.map(|c| palette.color(c)).unwrap_or(theme.text);
    let mut content = String::new();
    let mut runs = Vec::new();
    for span in &text.spans {
        if span.text.is_empty() {
            continue;
        }
        content.push_str(&span.text);
        runs.push(TextRun {
            len: span.text.len(),
            font: ui_font(
                theme,
                text.mono || span.mono,
                weight(span.weight.unwrap_or(text.weight)),
                text.italic || span.italic,
            ),
            color: span.color.map(|c| palette.color(c)).unwrap_or(base_color),
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    let el = div()
        .min_w_0()
        .text_size(size)
        .line_height(line_height)
        .text_color(base_color)
        .when(text.truncate, |el| el.truncate());
    let el = match text.align {
        Align::Start => el,
        Align::Center => el.text_center(),
        Align::End => el.text_right(),
    };
    el.child(StyledText::new(content).with_runs(runs))
        .into_any_element()
}

/// A headline figure over a short label: plain type, no tile.
fn stat(
    value: &str,
    label: &str,
    delta: Option<&str>,
    tone: Option<zuse_visual::Color>,
    theme: &Theme,
    palette: &Palette,
) -> AnyElement {
    let (size, line_height) = rems(zuse_visual::TextSize::Xxl);
    // A tone marks the change, not the figure; a figure with no change
    // takes the tone itself.
    let tone = tone.map(|c| palette.color(c));
    let has_delta = delta.is_some_and(|d| !d.is_empty());
    let value_color = tone.filter(|_| !has_delta).unwrap_or(theme.text);
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .flex()
                .flex_row()
                .items_baseline()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(size)
                        .line_height(line_height)
                        .text_color(value_color)
                        .child(StyledText::new(value.to_owned()).with_runs(vec![TextRun {
                            len: value.len(),
                            font: ui_font(theme, false, FontWeight::MEDIUM, false),
                            color: value_color,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        }])),
                )
                .when_some(delta.filter(|d| !d.is_empty()), |el, delta| {
                    el.child(
                        div()
                            .text_size(crate::typography::text_xs())
                            .line_height(crate::typography::ui_rems(18.0))
                            .text_color(tone.unwrap_or(theme.text_muted))
                            .child(delta.to_owned()),
                    )
                }),
        )
        .when(!label.is_empty(), |el| {
            el.child(
                div()
                    .text_size(crate::typography::text_xs())
                    .line_height(crate::typography::ui_rems(18.0))
                    .text_color(theme.text_muted)
                    .child(label.to_owned()),
            )
        })
        .into_any_element()
}

struct SliderSpec {
    label: Option<String>,
    value: f64,
    min: f64,
    max: f64,
    step: f64,
    handler: HandlerId,
    shown: String,
}

impl SliderSpec {
    /// The value under `x` on a track painted inset by half a thumb.
    fn value_at(&self, x: Pixels, bounds: Bounds<Pixels>) -> f64 {
        let inset = px(SLIDER_THUMB / 2.0);
        let width = (bounds.size.width - inset * 2.0).max(px(1.0));
        let t = f64::from(((x - bounds.origin.x - inset) / width).clamp(0.0, 1.0));
        let mut value = self.min + (self.max - self.min) * t;
        if self.step > 0.0 {
            value = self.min + ((value - self.min) / self.step).round() * self.step;
        }
        value.clamp(self.min, self.max)
    }
}

const SLIDER_TRACK: f32 = 4.0;
const SLIDER_THUMB: f32 = 14.0;

impl VisualFrame {
    fn slider(
        &mut self,
        spec: SliderSpec,
        key: SharedString,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fraction = ((spec.value - spec.min) / (spec.max - spec.min)).clamp(0.0, 1.0) as f32;
        let spec = Rc::new(spec);
        let (track, fill, thumb) = (theme.border, theme.accent, theme.text);
        let press = {
            let (spec, key) = (spec.clone(), key.clone());
            cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.local.borrow_mut().pressed = Some(key.clone());
                let bounds = this.slider_bounds(&key, window);
                if let Some(bounds) = bounds {
                    let value = spec.value_at(event.position.x, bounds);
                    this.dispatch(spec.handler, HandlerArg::Number(value), cx);
                }
            })
        };
        let drag_key = key.clone();
        let drag = {
            let (spec, key) = (spec.clone(), key.clone());
            cx.listener(
                move |this, event: &gpui::DragMoveEvent<VisualDrag>, _, cx| {
                    if event.drag(cx).0 != key {
                        return;
                    }
                    let value = spec.value_at(event.event.position.x, event.bounds);
                    if (value - spec.value).abs() > f64::EPSILON {
                        this.dispatch(spec.handler, HandlerArg::Number(value), cx);
                    }
                },
            )
        };
        let local = self.local.clone();
        let bounds_key = key.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .w_full()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .gap(px(12.0))
                    .text_size(crate::typography::text_xs())
                    .line_height(crate::typography::ui_rems(18.0))
                    .child(
                        div()
                            .text_color(theme.text_muted)
                            .child(spec.label.clone().unwrap_or_default()),
                    )
                    .child(div().text_color(theme.text).child(spec.shown.clone())),
            )
            .child(
                div()
                    .id(SharedString::from(format!(
                        "{}-slider",
                        self.element_id(&key)
                    )))
                    .h(px(SLIDER_THUMB + 4.0))
                    .w_full()
                    .cursor_pointer()
                    .role(gpui::Role::Slider)
                    .on_mouse_down(MouseButton::Left, press)
                    .on_drag(VisualDrag(drag_key), |_, _, _, cx| cx.new(|_| DragGhost))
                    .on_drag_move(drag)
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                local
                                    .borrow_mut()
                                    .charts
                                    .insert(bounds_key.clone(), ChartGeometry { plot: bounds });
                                bounds
                            },
                            move |_, bounds, window, _| {
                                let mid = bounds.center().y;
                                let left = bounds.origin.x + px(SLIDER_THUMB / 2.0);
                                let width = bounds.size.width - px(SLIDER_THUMB);
                                let at = left + width * fraction;
                                let bar =
                                    |from: Pixels, to: Pixels, color: Hsla, window: &mut Window| {
                                        window.paint_quad(
                                            gpui::fill(
                                                Bounds::from_corners(
                                                    point(from, mid - px(SLIDER_TRACK / 2.0)),
                                                    point(to, mid + px(SLIDER_TRACK / 2.0)),
                                                ),
                                                color,
                                            )
                                            .corner_radii(px(SLIDER_TRACK / 2.0)),
                                        );
                                    };
                                bar(left, left + width, track, window);
                                bar(left, at, fill, window);
                                window.paint_quad(
                                    gpui::fill(
                                        Bounds::centered_at(
                                            point(at, mid),
                                            gpui::size(px(SLIDER_THUMB), px(SLIDER_THUMB)),
                                        ),
                                        thumb,
                                    )
                                    .corner_radii(px(SLIDER_THUMB / 2.0)),
                                );
                            },
                        )
                        .size_full(),
                    ),
            )
            .into_any_element()
    }

    fn slider_bounds(&self, key: &SharedString, _: &Window) -> Option<Bounds<Pixels>> {
        self.local.borrow().charts.get(key).map(|g| g.plot)
    }

    /// Track the pointer over a drawn node (canvas, chart, scene).
    fn pointer_tracking(
        &self,
        el: gpui::Stateful<gpui::Div>,
        key: &SharedString,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let (move_key, hover_key) = (key.clone(), key.clone());
        el.on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
            this.local
                .borrow_mut()
                .pointers
                .insert(move_key.clone(), event.position);
            cx.notify();
        }))
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
            if !*hovered {
                this.local.borrow_mut().pointers.remove(&hover_key);
                cx.notify();
            }
        }))
    }

    fn canvas(
        &mut self,
        node: &zuse_visual::Canvas,
        key: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(runtime) = self.runtime.clone() else {
            return gpui::Empty.into_any_element();
        };
        let (local, generation, time) = (self.local.clone(), self.generation, self.time());
        let (draw, animate) = (node.draw, node.animate);
        let paint_palette = Rc::new(Palette::new(Theme::of(cx)));
        let cache_key = key.clone();
        let mut el = div()
            .id(self.element_id(&format!("{key}-canvas")))
            .w_full()
            .h(px(node.height));
        el = self.pointer_tracking(el, &key, cx);
        let (down_key, up_key) = (key.clone(), key.clone());
        el = el
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                    this.local.borrow_mut().pressed = Some(down_key.clone());
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _: &gpui::MouseUpEvent, _, cx| {
                    let mut local = this.local.borrow_mut();
                    if local.pressed.as_ref() == Some(&up_key) {
                        local.pressed = None;
                    }
                    drop(local);
                    cx.notify();
                }),
            );
        if let Some(handler) = node.on_click {
            el = el.cursor_pointer().on_click(cx.listener(
                move |this, event: &gpui::ClickEvent, _, cx| {
                    let origin = this
                        .local
                        .borrow()
                        .charts
                        .get(&cache_key)
                        .map(|g| g.plot.origin)
                        .unwrap_or_default();
                    let at = event.position() - origin;
                    this.dispatch(handler, HandlerArg::Point(at.x.into(), at.y.into()), cx);
                },
            ));
        }
        let geometry_key = key.clone();
        el.child(
            canvas(
                move |bounds, window, _| {
                    let mut state = local.borrow_mut();
                    state
                        .charts
                        .insert(geometry_key.clone(), ChartGeometry { plot: bounds });
                    let size = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                    let pointer = state.pointers.get(&key).map(|p| {
                        let at = *p - bounds.origin;
                        (
                            f32::from(at.x),
                            f32::from(at.y),
                            state.pressed.as_ref() == Some(&key),
                        )
                    });
                    let fresh = state.canvases.get(&key).filter(|cached| {
                        !animate
                            && cached.generation == generation
                            && cached.size == size
                            && cached.pointer == pointer
                    });
                    if let Some(cached) = fresh {
                        return Some(cached.commands.clone());
                    }
                    drop(state);
                    if animate {
                        window.request_animation_frame();
                    }
                    let drawn = runtime.borrow_mut().draw_canvas(
                        draw,
                        size.0,
                        size.1,
                        time,
                        pointer.map(|(x, y, down)| zuse_visual::Pointer { x, y, down }),
                    );
                    let mut state = local.borrow_mut();
                    match drawn {
                        Ok(commands) => {
                            let commands = Rc::new(commands);
                            state.canvases.insert(
                                key.clone(),
                                CanvasCache {
                                    generation,
                                    size,
                                    pointer,
                                    commands: commands.clone(),
                                },
                            );
                            state.draw_error = None;
                            Some(commands)
                        }
                        Err(error) => {
                            state.draw_error = Some(error.message);
                            None
                        }
                    }
                },
                move |bounds, commands, window, cx| {
                    if let Some(commands) = commands {
                        paint_commands(&commands, bounds.origin, &paint_palette, window, cx);
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
    }
}

// ---- painting -------------------------------------------------------------

fn at(origin: Point<Pixels>, [x, y]: [f32; 2]) -> Point<Pixels> {
    point(origin.x + px(x), origin.y + px(y))
}

fn stroke_path(
    points: impl IntoIterator<Item = Point<Pixels>>,
    closed: bool,
    width: f32,
    dash: Option<f32>,
    color: Hsla,
    window: &mut Window,
) {
    let mut builder = PathBuilder::stroke(px(width));
    if let Some(dash) = dash {
        builder = builder.dash_array(&[px(dash), px(dash)]);
    }
    let mut points = points.into_iter();
    let Some(first) = points.next() else {
        return;
    };
    builder.move_to(first);
    for p in points {
        builder.line_to(p);
    }
    if closed {
        builder.close();
    }
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

fn fill_path(points: impl IntoIterator<Item = Point<Pixels>>, color: Hsla, window: &mut Window) {
    let mut builder = PathBuilder::fill();
    let mut points = points.into_iter();
    let Some(first) = points.next() else {
        return;
    };
    builder.move_to(first);
    for p in points {
        builder.line_to(p);
    }
    builder.close();
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

/// A convex polygon as a triangle fan, skipping tessellation (3D faces).
fn fill_convex(points: &[Point<Pixels>], color: Hsla, window: &mut Window) {
    if points.len() < 3 {
        return;
    }
    let mut path = gpui::Path::new(points[0]);
    for p in &points[1..] {
        path.line_to(*p);
    }
    window.paint_path(path, color);
}

#[allow(clippy::too_many_arguments)]
fn paint_text(
    text: &str,
    at: Point<Pixels>,
    size: zuse_visual::TextSize,
    w: FontWeight,
    mono: bool,
    color: Hsla,
    align: Align,
    baseline: Align,
    window: &mut Window,
    cx: &mut App,
) -> Pixels {
    let theme = Theme::of(cx);
    let (font_size, line_height) = text_px(size, window);
    let run = TextRun {
        len: text.len(),
        font: ui_font(theme, mono, w, false),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(
        SharedString::from(text.to_owned()),
        font_size,
        &[run],
        None,
    );
    let width = line.width();
    let x = match align {
        Align::Start => at.x,
        Align::Center => at.x - width / 2.0,
        Align::End => at.x - width,
    };
    let y = match baseline {
        Align::Start => at.y,
        Align::Center => at.y - line_height / 2.0,
        Align::End => at.y - line_height,
    };
    let _ = line.paint(point(x, y), line_height, TextAlign::Left, None, window, cx);
    width
}

fn paint_commands(
    commands: &[DrawCmd],
    origin: Point<Pixels>,
    palette: &Palette,
    window: &mut Window,
    cx: &mut App,
) {
    for command in commands {
        match command {
            DrawCmd::Stroke {
                points,
                closed,
                color,
                width,
                dash,
            } => stroke_path(
                points.iter().map(|p| at(origin, *p)),
                *closed,
                *width,
                *dash,
                palette.color(*color),
                window,
            ),
            DrawCmd::Fill { points, color } => fill_path(
                points.iter().map(|p| at(origin, *p)),
                palette.color(*color),
                window,
            ),
            DrawCmd::Text(text) => {
                paint_text(
                    &text.text,
                    at(origin, [text.x, text.y]),
                    text.size,
                    weight(text.weight),
                    text.mono,
                    palette.color(text.color),
                    text.align,
                    text.baseline,
                    window,
                    cx,
                );
            }
        }
    }
}

// ---- 3D -------------------------------------------------------------------

impl VisualFrame {
    /// Drag to orbit a scene's or shader's camera, picking up from where a
    /// turntable `spin` has turned it.
    fn orbit_handlers(
        &self,
        mut el: gpui::Stateful<gpui::Div>,
        key: &SharedString,
        spin: f32,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let (down_key, drag_key, move_key, up_key, out_key) = (
            key.clone(),
            key.clone(),
            key.clone(),
            key.clone(),
            key.clone(),
        );
        let release = move |this: &mut VisualFrame, key: &SharedString| {
            if let Some(orbit) = this.local.borrow_mut().cameras.get_mut(key)
                && orbit.drag.take().is_some()
            {
                orbit.spin_epoch = Instant::now();
            }
        };
        el = el
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if let Some(orbit) = this.local.borrow_mut().cameras.get_mut(&down_key) {
                        orbit.yaw += spin * orbit.spin_epoch.elapsed().as_secs_f32();
                        orbit.drag = Some((event.position, orbit.yaw, orbit.pitch));
                    }
                    cx.notify();
                }),
            )
            .on_drag(VisualDrag(drag_key), |_, _, _, cx| cx.new(|_| DragGhost))
            .on_drag_move(cx.listener(
                move |this, event: &gpui::DragMoveEvent<VisualDrag>, _, cx| {
                    if event.drag(cx).0 != move_key {
                        return;
                    }
                    if let Some(orbit) = this.local.borrow_mut().cameras.get_mut(&move_key)
                        && let Some((start, yaw, pitch)) = orbit.drag
                    {
                        let delta = event.event.position - start;
                        orbit.yaw = yaw - f32::from(delta.x) * 0.01;
                        orbit.pitch = (pitch + f32::from(delta.y) * 0.01).clamp(-1.5, 1.5);
                    }
                    cx.notify();
                },
            ))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _: &gpui::MouseUpEvent, _, cx| {
                    release(this, &up_key);
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |this, _: &gpui::MouseUpEvent, _, cx| {
                    release(this, &out_key);
                    cx.notify();
                }),
            );
        el
    }

    /// A `ui.shader`: the script's GLSL run on the GPU every frame it
    /// animates, painted as an image like any other.
    fn shader(
        &mut self,
        node: &zuse_visual::ShaderNode,
        key: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let spin = if cx.reduce_motion() { 0.0 } else { node.spin };
        let animate = node.animate && !cx.reduce_motion();
        let orbit = *self
            .local
            .borrow_mut()
            .cameras
            .entry(key.clone())
            .or_insert(Orbit {
                yaw: node.yaw,
                pitch: node.pitch,
                spin_epoch: Instant::now(),
                drag: None,
            });
        let yaw = match orbit.drag {
            Some(_) => orbit.yaw,
            None => orbit.yaw + spin * orbit.spin_epoch.elapsed().as_secs_f32(),
        };
        let moving = animate || (spin != 0.0 && orbit.drag.is_none());
        let mut el = div()
            .id(self.element_id(&format!("{key}-shader")))
            .w_full()
            .h(px(node.height));
        el = self.pointer_tracking(el, &key, cx);
        let (down_key, up_key, out_key) = (key.clone(), key.clone(), key.clone());
        el = el
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    this.local
                        .borrow_mut()
                        .presses
                        .insert(down_key.clone(), event.position);
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _: &gpui::MouseUpEvent, _, cx| {
                    this.local.borrow_mut().presses.remove(&up_key);
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |this, _: &gpui::MouseUpEvent, _, cx| {
                    this.local.borrow_mut().presses.remove(&out_key);
                    cx.notify();
                }),
            );
        if node.orbit {
            el = self.orbit_handlers(el, &key, spin, cx);
        }
        let names: Vec<String> = node.inputs.iter().map(|(n, _)| n.clone()).collect();
        let mut inputs = [[0.0f32; 4]; zuse_visual::shader::MAX_INPUTS / 4];
        for (i, (_, value)) in node.inputs.iter().enumerate() {
            inputs[i / 4][i % 4] = *value;
        }
        let assets = self
            .runtime
            .as_ref()
            .map(|runtime| runtime.borrow().assets().clone())
            .unwrap_or_default();
        let textures: Vec<zuse_visual::TextureData> = node
            .textures
            .iter()
            // A missing one keeps its slot (and samples as clear).
            .map(|name| {
                zuse_visual::TextureData::Encoded(assets.get(name).unwrap_or_else(|| Arc::from([])))
            })
            .collect();
        let (code, buffers, blend, bloom, zoom) = (
            node.code.clone(),
            node.buffers.clone(),
            node.blend,
            node.bloom,
            node.zoom,
        );
        // Buffers evolve every frame, so a shader with any keeps running.
        let moving = moving || !buffers.is_empty() && !cx.reduce_motion();
        let (local, time, entity) = (self.local.clone(), self.time(), cx.entity().downgrade());
        el.child(
            canvas(
                move |bounds, window, cx| {
                    if moving {
                        window.request_animation_frame();
                    }
                    let scale = window.scale_factor();
                    let size = (
                        (f32::from(bounds.size.width) * scale).round().max(1.0) as u32,
                        (f32::from(bounds.size.height) * scale).round().max(1.0) as u32,
                    );
                    let mut state = local.borrow_mut();
                    // Shadertoy's mouse: pixels from the bottom-left; xy where
                    // the pointer is, zw where it went down while it's held
                    // (negative otherwise).
                    let device = |p: Point<Pixels>| {
                        let at = p - bounds.origin;
                        [
                            f32::from(at.x) * scale,
                            size.1 as f32 - f32::from(at.y) * scale,
                        ]
                    };
                    let mouse = match (state.presses.get(&key), state.pointers.get(&key)) {
                        (Some(start), Some(now)) => {
                            let ([x, y], [sx, sy]) = (device(*now), device(*start));
                            [x, y, sx, sy]
                        }
                        (None, Some(now)) => {
                            let [x, y] = device(*now);
                            [x, y, -1.0, -1.0]
                        }
                        _ => [0.0, 0.0, -1.0, -1.0],
                    };
                    let entry = state.shaders.entry(key.clone()).or_default();
                    // A still shader keeps the time it first showed.
                    let shown_time = if animate {
                        time
                    } else {
                        entry
                            .shown
                            .as_ref()
                            .map_or(0.0, |(u, _)| f64::from(u.time[0]))
                    };
                    let delta = if entry.frame == 0 {
                        0.0
                    } else {
                        (time - entry.last_time).max(0.0)
                    };
                    let uniforms = zuse_visual::shader::ShaderUniforms {
                        resolution: [size.0 as f32, size.1 as f32, scale, 0.0],
                        mouse,
                        camera: [yaw, orbit.pitch, zoom, 0.0],
                        time: [shown_time as f32, delta as f32, entry.frame as f32, 0.0],
                        inputs,
                        channels: Default::default(),
                    };
                    let unchanged = buffers.is_empty()
                        && entry.shown.as_ref().is_some_and(|(p, _)| {
                            p.resolution == uniforms.resolution
                                && p.mouse == uniforms.mouse
                                && p.camera == uniforms.camera
                                && p.inputs == uniforms.inputs
                                && (!animate || p.time[0] == uniforms.time[0])
                        });
                    let shown = entry.shown.as_ref().map(|(_, image)| image.clone());
                    // One frame in flight at a time; when it lands the view
                    // paints again and starts the next if anything moved.
                    if !unchanged && !entry.rendering {
                        entry.rendering = true;
                        entry.frame += 1;
                        entry.last_time = time;
                        let mut gpu_state = entry.gpu.take();
                        let (code, buffers, names, textures) = (
                            code.clone(),
                            buffers.clone(),
                            names.clone(),
                            textures.clone(),
                        );
                        let render = cx.background_executor().spawn(async move {
                            let rendered = zuse_visual_gpu::render_shader(
                                &zuse_visual_gpu::ShaderSpec {
                                    image: &code,
                                    buffers: &buffers,
                                    inputs: &names,
                                    blend,
                                    bloom,
                                    textures: &textures,
                                },
                                &uniforms,
                                size.0,
                                size.1,
                                &mut gpu_state,
                            )
                            .and_then(|frame| {
                                render_image(frame.width, frame.height, frame.bgra)
                                    .ok_or_else(|| "the shader's frame was malformed".to_owned())
                            });
                            (rendered, gpu_state)
                        });
                        let (local, key, entity) = (local.clone(), key.clone(), entity.clone());
                        cx.spawn(async move |cx| {
                            let (rendered, gpu_state) = render.await;
                            cx.update(|cx| {
                                let mut freed = Vec::new();
                                let mut state = local.borrow_mut();
                                match (state.shaders.get_mut(&key), rendered) {
                                    (Some(entry), Ok(image)) => {
                                        entry.rendering = false;
                                        entry.gpu = gpu_state;
                                        freed.extend(
                                            entry
                                                .shown
                                                .replace((uniforms, image))
                                                .map(|(_, old)| old),
                                        );
                                        state.draw_error = None;
                                    }
                                    (Some(entry), Err(error)) => {
                                        entry.rendering = false;
                                        entry.gpu = gpu_state;
                                        state.draw_error = Some(error);
                                    }
                                    // The node left the tree meanwhile.
                                    (None, Ok(image)) => freed.push(image),
                                    (None, Err(_)) => {}
                                }
                                drop(state);
                                free_images(freed, cx);
                                let _ = entity.update(cx, |_, cx| cx.notify());
                            })
                        })
                        .detach();
                    }
                    shown
                },
                move |bounds, image, window, _| {
                    if let Some(image) = image {
                        let _ =
                            window.paint_image(bounds, gpui::Corners::default(), image, 0, false);
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
    }

    fn scene(
        &mut self,
        node: &zuse_visual::SceneNode,
        key: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(runtime) = self.runtime.clone() else {
            return gpui::Empty.into_any_element();
        };
        let spin = if cx.reduce_motion() { 0.0 } else { node.spin };
        let orbit = *self
            .local
            .borrow_mut()
            .cameras
            .entry(key.clone())
            .or_insert(Orbit {
                yaw: node.yaw,
                pitch: node.pitch,
                spin_epoch: Instant::now(),
                drag: None,
            });
        let yaw = match orbit.drag {
            Some(_) => orbit.yaw,
            None => orbit.yaw + spin * orbit.spin_epoch.elapsed().as_secs_f32(),
        };
        let camera = zuse_visual::Camera {
            yaw,
            pitch: orbit.pitch,
            zoom: node.zoom,
        };
        let moving = (spin != 0.0 && orbit.drag.is_none()) || node.animate;
        let dragging = orbit.drag.is_some();
        let (local, generation, time) = (self.local.clone(), self.generation, self.time());
        let entity = cx.entity().downgrade();
        let (draw, animate) = (node.draw, node.animate);
        let paint_palette = Rc::new(Palette::new(Theme::of(cx)));
        let mut el = div()
            .id(self.element_id(&format!("{key}-scene")))
            .w_full()
            .h(px(node.height));
        el = self.pointer_tracking(el, &key, cx);
        if node.orbit {
            el = self.orbit_handlers(el, &key, spin, cx);
        }
        let pointer_key = key.clone();
        let render_palette = paint_palette.clone();
        el.child(
            canvas(
                move |bounds, window, cx| {
                    let paint_palette = &render_palette;
                    if moving {
                        window.request_animation_frame();
                    }
                    let mut state = local.borrow_mut();
                    let fresh = state
                        .scenes
                        .get(&key)
                        .is_some_and(|c| !animate && c.generation == generation);
                    if !fresh {
                        drop(state);
                        let drawn = runtime.borrow_mut().draw_scene(draw, time);
                        state = local.borrow_mut();
                        match drawn {
                            Ok(scene) => {
                                let scene = Arc::new(scene);
                                // A new drawing keeps the old image up (and the
                                // GPU targets) until its own frame lands.
                                match state.scenes.get_mut(&key) {
                                    Some(entry) => {
                                        entry.generation = generation;
                                        entry.drawing += 1;
                                        entry.scene = scene;
                                    }
                                    None => {
                                        state.scenes.insert(
                                            key.clone(),
                                            SceneCache {
                                                generation,
                                                drawing: 0,
                                                scene,
                                                image: None,
                                                final_cost: None,
                                                gpu: None,
                                                rendering: false,
                                            },
                                        );
                                    }
                                }
                                state.draw_error = None;
                            }
                            Err(error) => {
                                state.draw_error = Some(error.message);
                                return None;
                            }
                        }
                    }
                    // Always at full density. While the camera moves, a scene
                    // too heavy to supersample within a frame drops to one
                    // sample per pixel; at rest it is always supersampled.
                    let pixel_scale = window.scale_factor();
                    let cheap = state
                        .scenes
                        .get(&key)
                        .and_then(|c| c.final_cost)
                        .is_some_and(|cost| cost < std::time::Duration::from_millis(8));
                    // Quality only steers the software renderer; on the GPU
                    // a finished drag mustn't render the same frame again.
                    let quality = if (moving || dragging) && !cheap && !zuse_visual_gpu::available()
                    {
                        zuse_visual::Quality::Draft
                    } else {
                        zuse_visual::Quality::Final
                    };
                    let size = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                    let entry = state.scenes.get_mut(&key)?;
                    let raster_key = RasterKey {
                        yaw: camera.yaw,
                        pitch: camera.pitch,
                        zoom: camera.zoom,
                        size,
                        pixel_scale,
                        quality,
                        palette: palette_key(paint_palette),
                        drawing: entry.drawing,
                    };
                    let shown = entry.image.as_ref().map(|(_, image)| image.clone());
                    // One frame in flight at a time, on a background thread;
                    // when it lands the view paints again.
                    if entry.image.as_ref().map(|(k, _)| *k) != Some(raster_key) && !entry.rendering
                    {
                        entry.rendering = true;
                        let (scene, mut gpu_state) = (entry.scene.clone(), entry.gpu.take());
                        let palette = (**paint_palette).clone();
                        let render = cx.background_executor().spawn(async move {
                            let rgba = move |color| {
                                let rgba = palette.color(color).to_rgb();
                                [rgba.r, rgba.g, rgba.b, rgba.a]
                            };
                            // On the GPU when there is one (materials, shadows,
                            // glass, bloom); the software renderer otherwise.
                            let started = Instant::now();
                            let mut cost = None;
                            let (width, height, bgra, hints, labels) =
                                match zuse_visual_gpu::render_scene(
                                    &scene,
                                    camera,
                                    size.0,
                                    size.1,
                                    pixel_scale,
                                    &rgba,
                                    &mut gpu_state,
                                ) {
                                    Some(frame) => {
                                        let (hints, labels) =
                                            scene.annotations(camera, size.0, size.1);
                                        (frame.width, frame.height, frame.bgra, hints, labels)
                                    }
                                    None => {
                                        let raster = scene.render(
                                            camera,
                                            size.0,
                                            size.1,
                                            pixel_scale,
                                            quality,
                                            &rgba,
                                        );
                                        if quality == zuse_visual::Quality::Final {
                                            cost = Some(started.elapsed());
                                        }
                                        (
                                            raster.width,
                                            raster.height,
                                            raster.bgra,
                                            raster.hints,
                                            raster.labels,
                                        )
                                    }
                                };
                            let image = render_image(width, height, bgra).map(|image| SceneImage {
                                image,
                                hints: Arc::new(hints),
                                labels: Arc::new(labels),
                            });
                            (image, gpu_state, cost)
                        });
                        let (local, key, entity) = (local.clone(), key.clone(), entity.clone());
                        cx.spawn(async move |cx| {
                            let (image, gpu_state, cost) = render.await;
                            cx.update(|cx| {
                                let mut freed = Vec::new();
                                let mut state = local.borrow_mut();
                                match state.scenes.get_mut(&key) {
                                    Some(entry) => {
                                        entry.rendering = false;
                                        entry.gpu = gpu_state;
                                        if cost.is_some() {
                                            entry.final_cost = cost;
                                        }
                                        if let Some(image) = image {
                                            freed.extend(
                                                entry
                                                    .image
                                                    .replace((raster_key, image))
                                                    .map(|(_, old)| old.image),
                                            );
                                        }
                                    }
                                    // The node left the tree meanwhile.
                                    None => freed.extend(image.map(|image| image.image)),
                                }
                                drop(state);
                                free_images(freed, cx);
                                let _ = entity.update(cx, |_, cx| cx.notify());
                            })
                        })
                        .detach();
                    }
                    let image = shown?;
                    let hovered = state.pointers.get(&pointer_key).and_then(|p| {
                        let at = *p - bounds.origin;
                        let (x, y) = (f32::from(at.x), f32::from(at.y));
                        image
                            .hints
                            .iter()
                            .map(|([hx, hy], r, text)| ((hx - x).hypot(hy - y), *r, text))
                            .filter(|(d, r, _)| *d <= r + 6.0)
                            .min_by(|a, b| a.0.total_cmp(&b.0))
                            .map(|(_, _, text)| text.clone())
                    });
                    Some((image, hovered))
                },
                move |bounds, rendered, window, cx| {
                    let Some((image, hovered)) = rendered else {
                        return;
                    };
                    let _ = window.paint_image(
                        bounds,
                        gpui::Corners::default(),
                        image.image.clone(),
                        0,
                        false,
                    );
                    for label in image.labels.iter() {
                        paint_text(
                            &label.text,
                            at(bounds.origin, label.at),
                            label.size,
                            FontWeight::NORMAL,
                            false,
                            paint_palette.color(label.color),
                            Align::Center,
                            Align::End,
                            window,
                            cx,
                        );
                    }
                    if let Some(hint) = hovered {
                        paint_text(
                            &hint,
                            bounds.origin,
                            zuse_visual::TextSize::Sm,
                            FontWeight::MEDIUM,
                            false,
                            paint_palette.text,
                            Align::Start,
                            Align::Start,
                            window,
                            cx,
                        );
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
    }
}

/// Identifies a palette's colors, so a theme change re-renders scenes.
fn palette_key(palette: &Palette) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for color in [
        palette.text,
        palette.muted,
        palette.faint,
        palette.accent,
        palette.on_accent,
        palette.success,
        palette.warning,
        palette.danger,
        palette.border,
    ]
    .iter()
    .chain(palette.chart.iter())
    {
        for channel in [color.h, color.s, color.l, color.a] {
            channel.to_bits().hash(&mut hasher);
        }
    }
    hasher.finish()
}

// ---- charts ---------------------------------------------------------------

/// Gaps between the plot and its axis labels, in pixels.
const AXIS_GAP: f32 = 8.0;

struct ChartPlan {
    plot: Bounds<Pixels>,
    /// Value-axis domain and ticks.
    lo: f64,
    hi: f64,
    ticks: Vec<f64>,
    /// Scatter's numeric x domain and ticks.
    x_lo: f64,
    x_hi: f64,
    x_ticks: Vec<f64>,
    label_stride: usize,
    hover: Option<usize>,
    hover_point: Option<(usize, usize)>,
}

fn domain(lo: f64, hi: f64, include_zero: bool) -> (f64, f64, Vec<f64>) {
    let (mut lo, mut hi) = (lo, hi);
    if include_zero {
        lo = lo.min(0.0);
        hi = hi.max(0.0);
    }
    if !lo.is_finite() || !hi.is_finite() {
        return (0.0, 1.0, vec![0.0, 1.0]);
    }
    if (hi - lo).abs() < f64::EPSILON {
        hi = lo + lo.abs().max(1.0);
    }
    let ticks = zuse_visual::nice_ticks(lo, hi, 4);
    let step = if ticks.len() > 1 {
        ticks[1] - ticks[0]
    } else {
        (hi - lo).max(1.0)
    };
    let lo = (lo / step).floor() * step;
    let hi = (hi / step).ceil() * step;
    (lo, hi, zuse_visual::nice_ticks(lo, hi, 4))
}

fn value_range(chart: &zuse_visual::Chart) -> (f64, f64) {
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    if chart.kind == ChartKind::Scatter {
        for (_, y) in chart.series.iter().flat_map(|s| &s.points) {
            lo = lo.min(*y);
            hi = hi.max(*y);
        }
    } else if chart.stacked {
        let n = chart
            .series
            .iter()
            .map(|s| s.values.len())
            .max()
            .unwrap_or(0);
        for i in 0..n {
            let (mut pos, mut neg) = (0.0, 0.0);
            for s in &chart.series {
                match s.values.get(i).copied().flatten() {
                    Some(v) if v >= 0.0 => pos += v,
                    Some(v) => neg += v,
                    None => {}
                }
            }
            lo = lo.min(neg);
            hi = hi.max(pos);
        }
    } else {
        for v in chart.series.iter().flat_map(|s| s.values.iter().flatten()) {
            lo = lo.min(*v);
            hi = hi.max(*v);
        }
    }
    (chart.y_min.unwrap_or(lo), chart.y_max.unwrap_or(hi))
}

fn categories(chart: &zuse_visual::Chart) -> usize {
    chart
        .series
        .iter()
        .map(|s| s.values.len())
        .max()
        .unwrap_or(0)
        .max(chart.x.len())
}

fn measure(text: &str, size: zuse_visual::TextSize, window: &Window, cx: &App) -> f32 {
    let theme = Theme::of(cx);
    let (font_size, _) = text_px(size, window);
    let run = TextRun {
        len: text.len(),
        font: ui_font(theme, false, FontWeight::NORMAL, false),
        color: theme.text,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    f32::from(
        window
            .text_system()
            .shape_line(SharedString::from(text.to_owned()), font_size, &[run], None)
            .width(),
    )
}

impl VisualFrame {
    fn chart(
        &mut self,
        chart: &zuse_visual::Chart,
        key: SharedString,
        theme: &Theme,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chart = Rc::new(chart.clone());
        let n = categories(&chart);
        // The hovered category, from the plot the last paint laid out.
        let (hover, hover_point) = {
            let local = self.local.borrow();
            let geometry = local.charts.get(&key).copied();
            let pointer = local.pointers.get(&key).copied();
            match (geometry, pointer) {
                (Some(g), Some(p)) if g.plot.size.width > px(0.0) => {
                    let along = if chart.horizontal && chart.kind == ChartKind::Bar {
                        (p.y - g.plot.origin.y) / g.plot.size.height
                    } else {
                        (p.x - g.plot.origin.x) / g.plot.size.width
                    };
                    let ix = if chart.kind == ChartKind::Bar || n <= 1 {
                        (along * n as f32).floor()
                    } else {
                        (along * (n - 1) as f32).round()
                    };
                    let hover = (0.0..n as f32).contains(&ix).then_some(ix as usize);
                    (
                        hover.filter(|_| chart.kind != ChartKind::Scatter),
                        (chart.kind == ChartKind::Scatter)
                            .then(|| nearest_point(&chart, g.plot, p))
                            .flatten(),
                    )
                }
                _ => (None, None),
            }
        };

        // Legend and readout: plain type above the plot, the hovered values
        // inline with their series swatches.
        let readout_label = hover.and_then(|i| chart.x.get(i).cloned());
        let mut legend = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_x(px(14.0))
            .gap_y(px(2.0))
            .text_size(crate::typography::text_xs())
            .line_height(crate::typography::ui_rems(18.0))
            .text_color(theme.text_muted)
            .min_h(crate::typography::ui_rems(18.0));
        if let Some(label) = &readout_label {
            legend = legend.child(
                div()
                    .text_color(theme.text_strong)
                    .font_weight(FontWeight::MEDIUM)
                    .child(label.clone()),
            );
        }
        if let Some((s, p)) = hover_point {
            let (x, y) = chart.series[s].points[p];
            legend = legend.child(div().text_color(theme.text).child(format!(
                "{} · {}",
                chart.x_format.format(x),
                chart.format.format(y)
            )));
        }
        let show_legend = chart.legend
            && (chart.series.len() > 1 || hover.is_some())
            && chart.series.iter().any(|s| !s.name.is_empty());
        if show_legend || hover.is_some() {
            for series in chart.series.iter() {
                let value = hover.and_then(|i| series.values.get(i).copied().flatten());
                let mut entry = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_none()
                            .size(px(8.0))
                            .rounded(px(2.0))
                            .bg(palette.color(series.color)),
                    )
                    .child(series.name.clone());
                if let Some(value) = value {
                    entry = entry.child(
                        div()
                            .text_color(theme.text)
                            .child(chart.format.format(value)),
                    );
                }
                legend = legend.child(entry);
            }
        }

        let local = self.local.clone();
        let paint_palette = Rc::new(Palette::new(theme));
        let (plan_key, paint_chart) = (key.clone(), chart.clone());
        let mut plot = div()
            .id(self.element_id(&format!("{key}-chart")))
            .w_full()
            .h(px(chart.height));
        plot = self.pointer_tracking(plot, &key, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .w_full()
            .child(legend)
            .child(
                plot.child(
                    canvas(
                        move |bounds, window, cx| {
                            let plan = plan_chart(&chart, bounds, hover, hover_point, window, cx);
                            local
                                .borrow_mut()
                                .charts
                                .insert(plan_key.clone(), ChartGeometry { plot: plan.plot });
                            plan
                        },
                        move |_, plan, window, cx| {
                            paint_chart_plan(&paint_chart, &plan, &paint_palette, window, cx)
                        },
                    )
                    .size_full(),
                ),
            )
            .into_any_element()
    }
}

fn nearest_point(
    chart: &zuse_visual::Chart,
    plot: Bounds<Pixels>,
    pointer: Point<Pixels>,
) -> Option<(usize, usize)> {
    let (x_lo, x_hi) = x_extent(chart);
    let (lo, hi) = value_range(chart);
    let (x_lo, x_hi, _) = domain(x_lo, x_hi, false);
    let (lo, hi, _) = domain(lo, hi, false);
    let mut best = None;
    for (s, series) in chart.series.iter().enumerate() {
        for (p, (x, y)) in series.points.iter().enumerate() {
            let sx = plot.origin.x + plot.size.width * ((x - x_lo) / (x_hi - x_lo)) as f32;
            let sy = plot.origin.y + plot.size.height * (1.0 - ((y - lo) / (hi - lo)) as f32);
            let d = f32::from((sx - pointer.x).abs()).hypot(f32::from((sy - pointer.y).abs()));
            if d < 12.0 && best.is_none_or(|(bd, _, _)| d < bd) {
                best = Some((d, s, p));
            }
        }
    }
    best.map(|(_, s, p)| (s, p))
}

fn x_extent(chart: &zuse_visual::Chart) -> (f64, f64) {
    chart
        .series
        .iter()
        .flat_map(|s| &s.points)
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), (x, _)| {
            (lo.min(*x), hi.max(*x))
        })
}

fn plan_chart(
    chart: &zuse_visual::Chart,
    bounds: Bounds<Pixels>,
    hover: Option<usize>,
    hover_point: Option<(usize, usize)>,
    window: &mut Window,
    cx: &mut App,
) -> ChartPlan {
    use zuse_visual::TextSize::Xs;
    let (_, tick_line) = text_px(Xs, window);
    let tick_line = f32::from(tick_line);
    let scatter = chart.kind == ChartKind::Scatter;
    let bars = chart.kind == ChartKind::Bar;
    let horizontal = bars && chart.horizontal;
    let (lo, hi) = value_range(chart);
    let (lo, hi, ticks) = domain(lo, hi, !scatter);
    let (x_lo, x_hi, x_ticks) = if scatter {
        let (a, b) = x_extent(chart);
        domain(a, b, false)
    } else {
        (0.0, 1.0, Vec::new())
    };
    let n = categories(chart).max(1);
    // The left gutter fits the widest value tick, or the category labels on
    // a horizontal bar chart.
    let left = if horizontal {
        chart
            .x
            .iter()
            .map(|l| measure(l, Xs, window, cx))
            .fold(0.0, f32::max)
            .min(f32::from(bounds.size.width) * 0.35)
    } else {
        ticks
            .iter()
            .map(|t| measure(&chart.format.format(*t), Xs, window, cx))
            .fold(0.0, f32::max)
    } + AXIS_GAP;
    let top = tick_line / 2.0;
    let bottom = tick_line + AXIS_GAP / 2.0;
    let right = if horizontal || scatter { 12.0 } else { 4.0 };
    let plot = Bounds::from_corners(
        bounds.origin + point(px(left), px(top)),
        point(
            bounds.origin.x + bounds.size.width - px(right),
            bounds.origin.y + bounds.size.height - px(bottom),
        ),
    );
    // Thin the category labels until they don't collide.
    let label_stride = if horizontal || scatter {
        1
    } else {
        let widest = chart
            .x
            .iter()
            .map(|l| measure(l, Xs, window, cx))
            .fold(0.0, f32::max)
            + 12.0;
        let band = f32::from(plot.size.width) / n as f32;
        ((widest / band.max(1.0)).ceil() as usize).max(1)
    };
    ChartPlan {
        plot,
        lo,
        hi,
        ticks,
        x_lo,
        x_hi,
        x_ticks,
        label_stride,
        hover,
        hover_point,
    }
}

fn paint_chart_plan(
    chart: &zuse_visual::Chart,
    plan: &ChartPlan,
    palette: &Palette,
    window: &mut Window,
    cx: &mut App,
) {
    use zuse_visual::TextSize::Xs;
    let plot = plan.plot;
    if plot.size.width <= px(4.0) || plot.size.height <= px(4.0) {
        return;
    }
    let horizontal = chart.kind == ChartKind::Bar && chart.horizontal;
    let n = categories(chart).max(1);
    let (pw, ph) = (f32::from(plot.size.width), f32::from(plot.size.height));
    let (ox, oy) = (f32::from(plot.origin.x), f32::from(plot.origin.y));
    let value_t = |v: f64| ((v - plan.lo) / (plan.hi - plan.lo)) as f32;
    // Value -> screen along the value axis.
    let vy = |v: f64| oy + ph * (1.0 - value_t(v));
    let vx = |v: f64| ox + pw * value_t(v);
    let grid = palette.border;
    let muted = palette.muted;
    let hover_wash = Theme::of(cx).glass_hover();
    let p = |x: f32, y: f32| point(px(x), px(y));

    // Gridlines and value ticks.
    for tick in &plan.ticks {
        let label = chart.format.format(*tick);
        if horizontal {
            let x = vx(*tick);
            stroke_path([p(x, oy), p(x, oy + ph)], false, 1.0, None, grid, window);
            paint_text(
                &label,
                p(x, oy + ph + AXIS_GAP / 2.0),
                Xs,
                FontWeight::NORMAL,
                false,
                muted,
                Align::Center,
                Align::Start,
                window,
                cx,
            );
        } else {
            let y = vy(*tick);
            stroke_path([p(ox, y), p(ox + pw, y)], false, 1.0, None, grid, window);
            paint_text(
                &label,
                p(ox - AXIS_GAP, y),
                Xs,
                FontWeight::NORMAL,
                false,
                muted,
                Align::End,
                Align::Center,
                window,
                cx,
            );
        }
    }

    match chart.kind {
        ChartKind::Bar => {
            let band = if horizontal { ph } else { pw } / n as f32;
            if let Some(i) = plan.hover {
                let start = if horizontal { oy } else { ox } + band * i as f32;
                let rect = if horizontal {
                    Bounds::from_corners(p(ox, start), p(ox + pw, start + band))
                } else {
                    Bounds::from_corners(p(start, oy), p(start + band, oy + ph))
                };
                window.paint_quad(gpui::fill(rect, hover_wash).corner_radii(px(4.0)));
            }
            let groups = if chart.stacked {
                1
            } else {
                chart.series.len().max(1)
            };
            let inner = band * 0.72;
            let bar = (inner / groups as f32).max(1.0);
            for i in 0..n {
                let start = band * i as f32 + (band - inner) / 2.0;
                let (mut pos, mut neg) = (0.0f64, 0.0f64);
                for (s, series) in chart.series.iter().enumerate() {
                    let Some(v) = series.values.get(i).copied().flatten() else {
                        continue;
                    };
                    let (from, to) = if chart.stacked {
                        if v >= 0.0 {
                            pos += v;
                            (pos - v, pos)
                        } else {
                            neg += v;
                            (neg - v, neg)
                        }
                    } else {
                        (0.0f64.clamp(plan.lo, plan.hi), v)
                    };
                    let offset = if chart.stacked { 0.0 } else { bar * s as f32 };
                    let gap = if groups > 1 && !chart.stacked {
                        1.0
                    } else {
                        0.0
                    };
                    let rect = if horizontal {
                        let y = oy + start + offset;
                        let (a, b) = (vx(from), vx(to));
                        Bounds::from_corners(p(a.min(b), y), p(a.max(b), y + bar - gap))
                    } else {
                        let x = ox + start + offset;
                        let (a, b) = (vy(from), vy(to));
                        Bounds::from_corners(p(x, a.min(b)), p(x + bar - gap, a.max(b)))
                    };
                    let radius = if chart.stacked { 0.0 } else { 2.0 };
                    window.paint_quad(
                        gpui::fill(rect, palette.color(series.color)).corner_radii(px(radius)),
                    );
                }
            }
            // Category labels.
            for (i, label) in chart.x.iter().enumerate().take(n) {
                if i % plan.label_stride != 0 {
                    continue;
                }
                let center = band * (i as f32 + 0.5);
                if horizontal {
                    paint_text(
                        label,
                        p(ox - AXIS_GAP, oy + center),
                        Xs,
                        FontWeight::NORMAL,
                        false,
                        muted,
                        Align::End,
                        Align::Center,
                        window,
                        cx,
                    );
                } else {
                    paint_text(
                        label,
                        p(ox + center, oy + ph + AXIS_GAP / 2.0),
                        Xs,
                        FontWeight::NORMAL,
                        false,
                        muted,
                        Align::Center,
                        Align::Start,
                        window,
                        cx,
                    );
                }
            }
        }
        ChartKind::Line | ChartKind::Area => {
            let x_at = |i: usize| {
                if n <= 1 {
                    ox + pw / 2.0
                } else {
                    ox + pw * i as f32 / (n - 1) as f32
                }
            };
            if let Some(i) = plan.hover {
                let x = x_at(i);
                stroke_path(
                    [p(x, oy), p(x, oy + ph)],
                    false,
                    1.0,
                    None,
                    Theme::of(cx).border_strong,
                    window,
                );
            }
            let base = vy(0.0f64.clamp(plan.lo, plan.hi));
            for series in &chart.series {
                let color = palette.color(series.color);
                // Gaps split a series into runs.
                let mut runs: Vec<Vec<Point<Pixels>>> = vec![Vec::new()];
                for (i, v) in series.values.iter().enumerate() {
                    match v {
                        Some(v) => runs.last_mut().unwrap().push(p(x_at(i), vy(*v))),
                        None => runs.push(Vec::new()),
                    }
                }
                for run in runs.iter().filter(|r| !r.is_empty()) {
                    if chart.kind == ChartKind::Area && run.len() > 1 {
                        let mut area = run.clone();
                        area.push(point(run.last().unwrap().x, px(base)));
                        area.push(point(run[0].x, px(base)));
                        fill_path(
                            area,
                            Hsla {
                                a: color.a * 0.22,
                                ..color
                            },
                            window,
                        );
                    }
                    if run.len() == 1 {
                        fill_convex(&dot(run[0], 2.5), color, window);
                    } else {
                        stroke_path(run.iter().copied(), false, 1.75, None, color, window);
                    }
                }
                if let Some(i) = plan.hover
                    && let Some(Some(v)) = series.values.get(i)
                {
                    fill_convex(&dot(p(x_at(i), vy(*v)), 3.5), color, window);
                }
            }
            for (i, label) in chart.x.iter().enumerate().take(n) {
                if i % plan.label_stride != 0 {
                    continue;
                }
                let align = if n > 1 && i == 0 {
                    Align::Start
                } else if n > 1 && i == n - 1 {
                    Align::End
                } else {
                    Align::Center
                };
                paint_text(
                    label,
                    p(x_at(i), oy + ph + AXIS_GAP / 2.0),
                    Xs,
                    FontWeight::NORMAL,
                    false,
                    muted,
                    align,
                    Align::Start,
                    window,
                    cx,
                );
            }
        }
        ChartKind::Scatter => {
            let sx = |x: f64| ox + pw * ((x - plan.x_lo) / (plan.x_hi - plan.x_lo)) as f32;
            for tick in &plan.x_ticks {
                let x = sx(*tick);
                stroke_path([p(x, oy), p(x, oy + ph)], false, 1.0, None, grid, window);
                paint_text(
                    &chart.x_format.format(*tick),
                    p(x, oy + ph + AXIS_GAP / 2.0),
                    Xs,
                    FontWeight::NORMAL,
                    false,
                    muted,
                    Align::Center,
                    Align::Start,
                    window,
                    cx,
                );
            }
            for (s, series) in chart.series.iter().enumerate() {
                let color = palette.color(series.color);
                for (ix, (x, y)) in series.points.iter().enumerate() {
                    let r = if plan.hover_point == Some((s, ix)) {
                        5.0
                    } else {
                        3.0
                    };
                    fill_convex(&dot(p(sx(*x), vy(*y)), r), color, window);
                }
            }
        }
    }
}

fn dot(center: Point<Pixels>, radius: f32) -> Vec<Point<Pixels>> {
    (0..14)
        .map(|i| {
            let a = std::f32::consts::TAU * i as f32 / 14.0;
            center + point(px(radius * a.cos()), px(radius * a.sin()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    mod loading {
        use super::*;
        use crate::pull_request_test_support::{self as fixture, ScriptedRpc};
        use base64::Engine as _;
        use std::sync::Mutex;
        use std::time::Duration;

        const PATH: &str = "/data/uploads/v_1-visual.luau";
        const SCRIPT: &str = "return ui.text { 'Hello' }";

        /// One device's files by path.
        type Files = HashMap<String, Vec<u8>>;

        /// Files on each device (`None`: the connected engine itself),
        /// answering `ReadAttachmentChunk` like the engine does; every read
        /// records the device it was routed to.
        #[derive(Default)]
        struct Devices {
            files: Mutex<HashMap<Option<String>, Files>>,
            reachable: Mutex<Vec<Option<String>>>,
            /// Paths refused the way older engines refuse a missing file.
            refused: Mutex<Vec<String>>,
            reads: Mutex<Vec<Option<String>>>,
        }

        impl Devices {
            fn holding(device: Option<&str>, files: &[(&str, &[u8])]) -> Arc<Self> {
                let devices = Self::default();
                devices.put(device, files);
                Arc::new(devices)
            }

            fn put(&self, device: Option<&str>, files: &[(&str, &[u8])]) {
                let device = device.map(str::to_owned);
                self.reachable.lock().unwrap().push(device.clone());
                self.files
                    .lock()
                    .unwrap()
                    .entry(device)
                    .or_default()
                    .extend(
                        files
                            .iter()
                            .map(|(path, bytes)| ((*path).to_owned(), bytes.to_vec())),
                    );
            }

            fn rpc(self: &Arc<Self>) -> Arc<ScriptedRpc> {
                let devices = self.clone();
                ScriptedRpc::new(move |method, params| {
                    let devices = devices.clone();
                    async move {
                        assert_eq!(method, zuse_rpc::methods::READ_ATTACHMENT_CHUNK);
                        let device = params["targetDeviceId"].as_str().map(str::to_owned);
                        devices.reads.lock().unwrap().push(device.clone());
                        if !devices.reachable.lock().unwrap().contains(&device) {
                            return Err(zuse_rpc::RpcError::Failed("host unavailable".into()));
                        }
                        let path = params["path"].as_str().unwrap();
                        if devices.refused.lock().unwrap().iter().any(|p| p == path) {
                            return Err(zuse_rpc::RpcError::Failed(
                                "Attachment is outside the upload cache".into(),
                            ));
                        }
                        let bytes = devices
                            .files
                            .lock()
                            .unwrap()
                            .get(&device)
                            .and_then(|files| files.get(path).cloned());
                        match bytes {
                            Some(bytes) => zuse_rpc::RpcReply::value(&serde_json::json!({
                                "name": path.rsplit('/').next(),
                                "mimeType": "application/octet-stream",
                                "data": base64::engine::general_purpose::STANDARD.encode(&bytes),
                                "nextOffset": bytes.len(),
                                "done": true,
                            })),
                            None => Err(zuse_rpc::RpcError::Failed(
                                zuse_protocol::ATTACHMENT_NOT_FOUND.into(),
                            )),
                        }
                    }
                })
            }
        }

        struct Harness {
            runtime: tokio::runtime::Runtime,
            state: Entity<AppState>,
            frame: Entity<VisualFrame>,
        }

        /// A frame for a visual published by `devices[0]` (empty: not
        /// recorded), falling back to the rest, in a chat whose
        /// state is `state` (the frame is made before any engine attaches
        /// when `rpc` is `None`).
        fn harness(
            cx: &mut gpui::TestAppContext,
            rpc: Option<&Arc<ScriptedRpc>>,
            setup: impl FnOnce(&mut AppState),
            devices: &[&str],
        ) -> Harness {
            let runtime = fixture::runtime();
            fixture::init(cx);
            let entered = runtime.enter();
            let publisher = devices[0].to_owned();
            let fallbacks = devices[1..].iter().map(|d| (*d).to_owned()).collect();
            let (state, frame) = cx.update(|cx| {
                let state = fixture::state(cx, rpc.map(|rpc| rpc.client()));
                state.update(cx, |state, _| setup(state));
                let source = VisualSource {
                    state: state.clone(),
                    path: PATH.into(),
                    publisher,
                    fallbacks,
                };
                let frame =
                    cx.new(|cx| VisualFrame::new("e1#v:1".into(), "Chart".into(), source, cx));
                (state, frame)
            });
            drop(entered);
            Harness {
                runtime,
                state,
                frame,
            }
        }

        impl Harness {
            fn load(&self, cx: &gpui::TestAppContext) -> Load {
                self.frame.read_with(cx, |frame, _| frame.load.clone())
            }

            /// Until no read is in flight (rendered, failed, waiting for a
            /// connection, or waiting out a retry delay).
            fn settle(&self, cx: &mut gpui::TestAppContext, rpc: &ScriptedRpc) {
                let _runtime = self.runtime.enter();
                rpc.settle(cx, &self.runtime, |cx| {
                    self.frame
                        .read_with(cx, |frame, _| frame.read_task.is_none())
                });
            }
        }

        fn rendered(harness: &Harness, cx: &gpui::TestAppContext) -> bool {
            harness.load(cx) == Load::Ready
                && harness.frame.read_with(cx, |frame, _| frame.tree.is_some())
        }

        #[test]
        fn read_targets_go_direct_for_this_device_and_relay_for_others() {
            let devices = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
            assert_eq!(
                read_targets("local", &devices(&["local"]), Some("local")),
                [None]
            );
            assert_eq!(
                read_targets("laptop", &devices(&["local"]), Some("local")),
                [Some("laptop".to_owned()), None]
            );
            // Not probed yet: the connected engine is still tried last.
            assert_eq!(
                read_targets("laptop", &[], None),
                [Some("laptop".to_owned()), None]
            );
            assert_eq!(
                read_targets("", &devices(&["desk"]), Some("local")),
                [Some("desk".to_owned()), None]
            );
        }

        #[gpui::test]
        fn a_local_chat_visual_renders_from_this_device(cx: &mut gpui::TestAppContext) {
            let devices = Devices::holding(None, &[(PATH, SCRIPT.as_bytes())]);
            let rpc = devices.rpc();
            let harness = harness(
                cx,
                Some(&rpc),
                |state| state.local_device_id = Some("local".into()),
                &["local"],
            );
            harness.settle(cx, &rpc);
            assert!(rendered(&harness, cx), "{:?}", harness.load(cx));
            assert!(devices.reads.lock().unwrap().iter().all(Option::is_none));
        }

        #[gpui::test]
        fn a_remote_device_visual_reads_through_its_device(cx: &mut gpui::TestAppContext) {
            let assets: &[u8] = br#"["sky.hdr"]"#;
            let devices = Devices::holding(
                Some("laptop"),
                &[
                    (PATH, SCRIPT.as_bytes()),
                    ("/data/uploads/v_1-assets.json", assets),
                    ("/data/uploads/v_1-asset-sky.hdr", b"hdr"),
                ],
            );
            let rpc = devices.rpc();
            let harness = harness(
                cx,
                Some(&rpc),
                |state| state.local_device_id = Some("local".into()),
                &["laptop", "local"],
            );
            harness.settle(cx, &rpc);
            assert!(rendered(&harness, cx), "{:?}", harness.load(cx));
            let reads = devices.reads.lock().unwrap().clone();
            assert_eq!(reads.len(), 3, "script, manifest and asset: {reads:?}");
            assert!(reads.iter().all(|read| read.as_deref() == Some("laptop")));
        }

        /// A cloud chat paints its history before its computer connects. The
        /// visual waited for nothing and kept "Visual unavailable" forever.
        #[gpui::test]
        fn a_cloud_chat_visual_waits_for_its_computer_then_renders(cx: &mut gpui::TestAppContext) {
            let devices = Devices::holding(None, &[(PATH, SCRIPT.as_bytes())]);
            let rpc = devices.rpc();
            let harness = harness(
                cx,
                None,
                |state| state.hosted_on_cloud_computer = true,
                &["computer"],
            );
            cx.run_until_parked();
            assert_eq!(harness.load(cx), Load::Waiting);
            assert!(
                harness
                    .state
                    .read_with(cx, |state, _| state.cloud_computer_asleep())
            );
            harness.state.update(cx, |state, cx| {
                let _entered = harness.runtime.enter();
                state.set_test_engine(crate::state::EngineHandle::from_test_client(rpc.client()));
                state.local_device_id = Some("computer".into());
                cx.notify();
            });
            harness.settle(cx, &rpc);
            assert!(rendered(&harness, cx), "{:?}", harness.load(cx));
            assert!(devices.reads.lock().unwrap().iter().all(Option::is_none));
        }

        /// Asleep, the visual is a disabled tile; clicking it wakes the
        /// computer once and says so.
        #[gpui::test]
        fn an_asleep_visual_wakes_its_computer_when_clicked(cx: &mut gpui::TestAppContext) {
            let runtime = fixture::runtime();
            fixture::init(cx);
            let _entered = runtime.enter();
            let (frame, cx) = cx.add_window_view(|_, cx| {
                let state = fixture::state(cx, None);
                state.update(cx, |state, _| state.hosted_on_cloud_computer = true);
                let source = VisualSource {
                    state,
                    path: PATH.into(),
                    publisher: "computer".into(),
                    fallbacks: Vec::new(),
                };
                VisualFrame::new("e1#v:1".into(), "Chart".into(), source, cx)
            });
            cx.run_until_parked();
            let tile = cx.debug_bounds("visual-asleep").expect("the asleep tile");
            assert!(tile.size.height >= px(160.0));
            let requests = |cx: &mut gpui::VisualTestContext| {
                frame.read_with(cx, |frame, cx| {
                    frame.source.state.read(cx).cloud_wake_requests
                })
            };
            assert_eq!(requests(cx), 0);
            cx.simulate_click(tile.center(), gpui::Modifiers::default());
            cx.run_until_parked();
            assert_eq!(requests(cx), 1);
            frame.read_with(cx, |frame, _| assert!(frame.wake_requested));
            // Waking: a second click doesn't ask again.
            let tile = cx.debug_bounds("visual-asleep").unwrap();
            cx.simulate_click(tile.center(), gpui::Modifiers::default());
            cx.run_until_parked();
            assert_eq!(requests(cx), 1);
        }

        #[gpui::test]
        fn a_deleted_visual_reads_as_expired_and_offers_a_retry(cx: &mut gpui::TestAppContext) {
            let devices = Devices::holding(None, &[]);
            let rpc = devices.rpc();
            let harness = harness(
                cx,
                Some(&rpc),
                |state| state.local_device_id = Some("local".into()),
                &["local"],
            );
            harness.settle(cx, &rpc);
            assert_eq!(
                harness.load(cx),
                Load::Failed {
                    message: "Visual expired".into(),
                    retry: true,
                }
            );
            // It comes back (restored files), and Retry shows it.
            devices.put(None, &[(PATH, SCRIPT.as_bytes())]);
            harness.frame.update(cx, |frame, cx| frame.retry(cx));
            harness.settle(cx, &rpc);
            assert!(rendered(&harness, cx), "{:?}", harness.load(cx));
        }

        #[gpui::test]
        fn an_unreachable_visual_is_read_again_until_it_answers(cx: &mut gpui::TestAppContext) {
            let devices = Arc::new(Devices::default());
            let rpc = devices.rpc();
            let harness = harness(
                cx,
                Some(&rpc),
                |state| state.local_device_id = Some("local".into()),
                &["laptop", "local"],
            );
            harness.settle(cx, &rpc);
            assert_eq!(harness.load(cx), Load::Loading, "waiting to retry");
            devices.put(Some("laptop"), &[(PATH, SCRIPT.as_bytes())]);
            cx.executor().advance_clock(RETRY_DELAYS[0]);
            harness.settle(cx, &rpc);
            assert!(rendered(&harness, cx), "{:?}", harness.load(cx));
        }

        /// Without a recorded publisher, one device lacking the file proves
        /// nothing while another that may hold it is unreachable.
        #[gpui::test]
        fn an_unknown_publisher_missing_on_one_device_is_not_expired(
            cx: &mut gpui::TestAppContext,
        ) {
            let devices = Devices::holding(None, &[]);
            let rpc = devices.rpc();
            let harness = harness(
                cx,
                Some(&rpc),
                |state| state.local_device_id = Some("local".into()),
                &["", "local", "laptop"],
            );
            harness.settle(cx, &rpc);
            assert_eq!(harness.load(cx), Load::Loading, "waiting to retry");
            devices.put(Some("laptop"), &[(PATH, SCRIPT.as_bytes())]);
            cx.executor().advance_clock(RETRY_DELAYS[0]);
            harness.settle(cx, &rpc);
            assert!(rendered(&harness, cx), "{:?}", harness.load(cx));
        }

        /// Older engines refuse a missing manifest instead of saying it's
        /// missing: a visual without assets still renders. A listed asset
        /// that can't be read keeps the visual from rendering without it.
        #[test]
        fn images_decode_only_displayable_assets_with_their_size() {
            let mut png = Vec::new();
            ::image::RgbaImage::from_pixel(40, 20, ::image::Rgba([10, 20, 30, 255]))
                .write_to(
                    &mut std::io::Cursor::new(&mut png),
                    ::image::ImageFormat::Png,
                )
                .unwrap();
            let (image, width, height) = decode_image(&png).unwrap();
            assert_eq!((width, height), (40, 20));
            assert_eq!(image.format, gpui::ImageFormat::Png);
            assert!(decode_image(b"not an image").is_none());
        }

        #[gpui::test]
        fn image_visuals_load_their_asset(cx: &mut gpui::TestAppContext) {
            let mut png = Vec::new();
            ::image::RgbaImage::from_pixel(40, 20, ::image::Rgba([10, 20, 30, 255]))
                .write_to(
                    &mut std::io::Cursor::new(&mut png),
                    ::image::ImageFormat::Png,
                )
                .unwrap();
            let script: &[u8] = br#"return ui.image { asset = "shot.png", alt = "A screenshot" }"#;
            let devices = Devices::holding(
                None,
                &[
                    (PATH, script),
                    ("/data/uploads/v_1-assets.json", br#"["shot.png"]"#),
                    ("/data/uploads/v_1-asset-shot.png", &png),
                ],
            );
            let rpc = devices.rpc();
            let frame = harness(
                cx,
                Some(&rpc),
                |state| state.local_device_id = Some("local".into()),
                &["local"],
            );
            frame.settle(cx, &rpc);
            assert!(rendered(&frame, cx), "{:?}", frame.load(cx));
            frame.frame.read_with(cx, |frame, _| {
                assert!(matches!(
                    &frame.tree.as_ref().unwrap().kind,
                    NodeKind::Image { asset, .. } if asset == "shot.png"
                ));
                let runtime = frame.runtime.as_ref().unwrap().borrow();
                assert_eq!(runtime.assets().get("shot.png").as_deref(), Some(&png[..]));
            });
        }

        #[gpui::test]
        fn a_manifest_is_optional_but_its_assets_are_not(cx: &mut gpui::TestAppContext) {
            let devices = Devices::holding(None, &[(PATH, SCRIPT.as_bytes())]);
            devices
                .refused
                .lock()
                .unwrap()
                .push("/data/uploads/v_1-assets.json".into());
            let rpc = devices.rpc();
            let frame = harness(
                cx,
                Some(&rpc),
                |state| state.local_device_id = Some("local".into()),
                &["local"],
            );
            frame.settle(cx, &rpc);
            assert!(rendered(&frame, cx), "{:?}", frame.load(cx));

            let assets: &[u8] = br#"["sky.hdr"]"#;
            let devices = Devices::holding(
                None,
                &[
                    (PATH, SCRIPT.as_bytes()),
                    ("/data/uploads/v_1-assets.json", assets),
                ],
            );
            devices
                .refused
                .lock()
                .unwrap()
                .push("/data/uploads/v_1-asset-sky.hdr".into());
            let rpc = devices.rpc();
            let frame = harness(
                cx,
                Some(&rpc),
                |state| state.local_device_id = Some("local".into()),
                &["local"],
            );
            frame.settle(cx, &rpc);
            assert_eq!(frame.load(cx), Load::Loading, "waiting to retry");
        }

        #[gpui::test]
        fn a_visual_that_never_answers_offers_a_retry(cx: &mut gpui::TestAppContext) {
            let devices = Arc::new(Devices::default());
            let rpc = devices.rpc();
            let harness = harness(
                cx,
                Some(&rpc),
                |state| state.local_device_id = Some("local".into()),
                &["laptop", "local"],
            );
            harness.settle(cx, &rpc);
            for delay in RETRY_DELAYS {
                cx.executor()
                    .advance_clock(delay + Duration::from_millis(1));
                harness.settle(cx, &rpc);
            }
            assert_eq!(
                harness.load(cx),
                Load::Failed {
                    message: "Visual unavailable".into(),
                    retry: true,
                }
            );
        }
    }

    #[test]
    fn chart_series_drops_the_fixed_hue_nearest_the_accent() {
        let theme = Theme::dark();
        let series = chart_series(&theme);
        assert_eq!(series[0], theme.accent_strong);
        // Six distinct colors.
        for (i, a) in series.iter().enumerate() {
            for b in &series[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }

    #[test]
    fn every_token_resolves_against_the_theme() {
        for theme in [Theme::dark(), Theme::light()] {
            let palette = Palette::new(&theme);
            for name in zuse_visual::TOKEN_NAMES {
                let token = Token::parse(name).unwrap();
                let color = palette.token(token);
                assert!(color.a > 0.0, "{name}");
            }
            assert_eq!(palette.token(Token::Text), theme.text);
            let half = palette.color(zuse_visual::Color::token(Token::Accent).with_alpha(0.5));
            assert!((half.a - theme.accent.a * 0.5).abs() < 1e-6);
        }
    }

    #[test]
    fn domains_include_zero_for_bars_and_land_on_ticks() {
        let (lo, hi, ticks) = domain(12.0, 87.0, true);
        assert_eq!(lo, 0.0);
        assert_eq!(hi, 100.0);
        assert_eq!(ticks.first(), Some(&0.0));
        assert_eq!(ticks.last(), Some(&100.0));
        let (lo, hi, _) = domain(-3.0, 7.0, false);
        assert!(lo <= -3.0 && hi >= 7.0);
    }
}
