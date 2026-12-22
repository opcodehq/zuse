//! macOS menu bar extra (`NSStatusBar` / `NSStatusItem`) for quick access to
//! Appshots, Interns, recent Threads, Settings, and app lifecycle actions.
//!
//! Pure snapshot, shortcut formatting, and icon rasterization live at the top
//! level so unit tests exercise them on every platform. The thin AppKit bridge
//! in `#[cfg(target_os = "macos")] mod macos` runs on the main thread, rebuilds
//! its `NSMenu` lazily inside `menuNeedsUpdate:`, and forwards clicks to GPUI
//! over an unbounded channel (never borrowing `App` re-entrantly inside AppKit).

use base64::Engine as _;
use futures::channel::mpsc;
use tiny_skia::{
    Color, FillRule, Mask, Paint, PathBuilder, Pixmap, PremultipliedColorU8, Transform,
};
use zuse_protocol::ChatIndicator;
use zuse_protocol::interns::{InternAvatar, avatar_image_ok};
use zuse_protocol::presentation::intern_mascots::{self, Act, MascotStyle, Mood, SIDE, Step};

/// Zuse brand mark rendered as the macOS menu bar template icon.
const ZUSE_LOGO_SVG: &str = include_str!("../assets/icons/zuse-logo.svg");

/// Logical point size for the menu bar status icon and dropdown row icons.
#[cfg(all(target_os = "macos", not(test)))]
const ICON_PT: f64 = 18.0;
/// 2× Retina pixel buffer size for crisp menu bar and dropdown icons.
const ICON_PX: u32 = 36;
/// Maximum number of recent/active threads shown in the menu bar dropdown.
pub(crate) const MAX_STATUS_THREADS: usize = 5;
/// Maximum display characters for a thread title in the menu bar dropdown.
const MAX_THREAD_TITLE_CHARS: usize = 38;

/// Actions emitted when the user clicks an item in the macOS status bar menu.
#[cfg_attr(any(not(target_os = "macos"), test), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StatusBarAction {
    CaptureAppshot,
    OpenIntern {
        window_id: Option<gpui::WindowId>,
        computer_key: String,
        chat_id: String,
    },
    OpenThread {
        window_id: Option<gpui::WindowId>,
        computer_key: String,
        chat_id: String,
    },
    OpenApp,
    OpenSettings,
    Quit,
}

/// One Intern row in the status bar menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StatusIntern {
    pub id: String,
    pub window_id: Option<gpui::WindowId>,
    pub computer_key: String,
    pub chat_id: String,
    pub name: String,
    pub avatar: InternAvatar,
    pub avatar_image: Option<String>,
    pub mood: Mood,
}

/// One recent/active Thread row in the status bar menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StatusThread {
    pub window_id: Option<gpui::WindowId>,
    pub computer_key: String,
    pub chat_id: String,
    pub title: String,
    pub status: ChatIndicator,
}

/// Sort thread candidates by live status urgency, then global recency
/// (newest first), then chat id for determinism, capped to [`MAX_STATUS_THREADS`].
pub(crate) fn sort_and_limit_threads(
    mut candidates: Vec<(chrono::DateTime<chrono::Utc>, StatusThread)>,
) -> Vec<StatusThread> {
    candidates.sort_by(|(recency_a, a), (recency_b, b)| {
        thread_priority(a.status)
            .cmp(&thread_priority(b.status))
            .then_with(|| recency_b.cmp(recency_a))
            .then_with(|| a.chat_id.cmp(&b.chat_id))
    });
    candidates
        .into_iter()
        .take(MAX_STATUS_THREADS)
        .map(|(_, thread)| thread)
        .collect()
}

fn thread_priority(status: ChatIndicator) -> u8 {
    match status {
        ChatIndicator::AwaitingInput => 0,
        ChatIndicator::Working => 1,
        ChatIndicator::Errored => 2,
        ChatIndicator::Completed => 3,
        ChatIndicator::Idle => 4,
    }
}

/// Everything the status bar menu needs to render itself without touching GPUI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StatusBarSnapshot {
    pub interns: Vec<StatusIntern>,
    pub threads: Vec<StatusThread>,
    pub appshot_shortcut: Option<String>,
    pub appshots_enabled: bool,
    pub mascot_style: MascotStyle,
}

impl Default for StatusBarSnapshot {
    fn default() -> Self {
        Self {
            interns: Vec::new(),
            threads: Vec::new(),
            appshot_shortcut: Some(
                crate::settings::ShortcutId::CaptureAppshot
                    .default_combo()
                    .to_owned(),
            ),
            appshots_enabled: false,
            mascot_style: MascotStyle::default(),
        }
    }
}

/// Truncate a thread title to fit cleanly in a macOS dropdown menu row.
pub(crate) fn format_thread_title(raw: Option<&str>) -> String {
    let trimmed = raw.map(str::trim).unwrap_or("");
    if trimmed.is_empty() {
        return "Untitled thread".to_owned();
    }
    let mut chars = trimmed.chars();
    let head: String = chars.by_ref().take(MAX_THREAD_TITLE_CHARS).collect();
    if chars.next().is_some() {
        format!("{}…", head.trim_end())
    } else {
        head
    }
}

/// Parsed native `NSMenuItem` key equivalent and modifier flags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeyEquivalent {
    pub key: String,
    pub control: bool,
    pub option: bool,
    pub shift: bool,
    pub command: bool,
}

/// Convert a Zuse shortcut combo (e.g. `"ctrl-alt-space"`, `"cmd-,"`) into a
/// native macOS `NSMenuItem` key equivalent.
pub(crate) fn parse_key_equivalent(combo: &str) -> Option<KeyEquivalent> {
    crate::appshots::validate_shortcut(combo).ok()?;
    let stroke = gpui::Keystroke::parse(&crate::settings::platform_combo(combo)).ok()?;
    let key = match stroke.key.as_str() {
        "space" => " ".to_owned(),
        "enter" => "\r".to_owned(),
        "tab" => "\t".to_owned(),
        "backspace" => "\u{0008}".to_owned(),
        "delete" => "\u{007f}".to_owned(),
        "insert" => "\u{f727}".to_owned(),
        "up" => "\u{f700}".to_owned(),
        "down" => "\u{f701}".to_owned(),
        "left" => "\u{f702}".to_owned(),
        "right" => "\u{f703}".to_owned(),
        "home" => "\u{f729}".to_owned(),
        "end" => "\u{f72b}".to_owned(),
        "pageup" => "\u{f72c}".to_owned(),
        "pagedown" => "\u{f72d}".to_owned(),
        k if k.starts_with('f') => {
            let n = k[1..].parse::<u32>().ok()?;
            if !(1..=20).contains(&n) {
                return None;
            }
            // AppKit NSF1FunctionKey (0xF704) through NSF20FunctionKey (0xF717).
            char::from_u32(0xF704 + (n - 1))?.to_string()
        }
        k if k.len() == 1 => k.to_ascii_lowercase(),
        _ => return None,
    };
    Some(KeyEquivalent {
        key,
        control: stroke.modifiers.control,
        option: stroke.modifiers.alt,
        shift: stroke.modifiers.shift,
        command: stroke.modifiers.platform,
    })
}

/// Install the macOS status bar item and return the stream of user actions.
/// On non-macOS platforms this is a no-op returning an idle receiver.
pub(crate) fn init() -> mpsc::UnboundedReceiver<StatusBarAction> {
    let (tx, rx) = mpsc::unbounded();
    #[cfg(all(target_os = "macos", not(test)))]
    macos::init(tx);
    #[cfg(not(all(target_os = "macos", not(test))))]
    drop(tx);
    rx
}

/// Push the latest snapshot to the status bar menu. Cheap no-op if unchanged.
pub(crate) fn sync(snapshot: StatusBarSnapshot) {
    #[cfg(all(target_os = "macos", not(test)))]
    macos::sync(snapshot);
    #[cfg(not(all(target_os = "macos", not(test))))]
    drop(snapshot);
}

/// Render Zuse's brand mark (`zuse-logo.svg`) as a monochrome macOS menu bar
/// template icon (`isTemplate = true`), so macOS automatically tints it for
/// light and dark menu bars.
pub(crate) fn render_template_icon_png(size_px: u32) -> Option<Vec<u8>> {
    let tree = usvg::Tree::from_str(ZUSE_LOGO_SVG, &usvg::Options::default()).ok()?;
    let mut pixmap = Pixmap::new(size_px, size_px)?;
    let svg_size = tree.size();
    let pad = size_px as f32 * 0.12;
    let avail = size_px as f32 - pad * 2.0;
    let scale = (avail / svg_size.width()).min(avail / svg_size.height());
    let dx = (size_px as f32 - svg_size.width() * scale) * 0.5;
    let dy = (size_px as f32 - svg_size.height() * scale) * 0.5;
    let base = Transform::from_translate(dx, dy).pre_scale(scale, scale);

    let mut paint = Paint::default();
    paint.anti_alias = true;
    paint.set_color(Color::from_rgba8(0, 0, 0, 255));

    render_usvg_group(tree.root(), base, &paint, &mut pixmap);
    pixmap.encode_png().ok()
}

fn render_usvg_group(group: &usvg::Group, base: Transform, paint: &Paint<'_>, pixmap: &mut Pixmap) {
    for child in group.children() {
        match child {
            usvg::Node::Group(sub) => render_usvg_group(sub, base, paint, pixmap),
            usvg::Node::Path(path) => {
                if !path.is_visible() {
                    continue;
                }
                let mut pb = PathBuilder::new();
                for seg in path.data().segments() {
                    match seg {
                        usvg::tiny_skia_path::PathSegment::MoveTo(p) => pb.move_to(p.x, p.y),
                        usvg::tiny_skia_path::PathSegment::LineTo(p) => pb.line_to(p.x, p.y),
                        usvg::tiny_skia_path::PathSegment::QuadTo(p1, p2) => {
                            pb.quad_to(p1.x, p1.y, p2.x, p2.y)
                        }
                        usvg::tiny_skia_path::PathSegment::CubicTo(p1, p2, p3) => {
                            pb.cubic_to(p1.x, p1.y, p2.x, p2.y, p3.x, p3.y)
                        }
                        usvg::tiny_skia_path::PathSegment::Close => pb.close(),
                    }
                }
                let Some(skia_path) = pb.finish() else {
                    continue;
                };
                let t = path.abs_transform();
                let xform =
                    base.pre_concat(Transform::from_row(t.sx, t.ky, t.kx, t.sy, t.tx, t.ty));
                pixmap.fill_path(&skia_path, paint, FillRule::Winding, xform, None);
            }
            _ => {}
        }
    }
}

/// Render an Intern's icon (custom rounded photo if present, else its real
/// `intern_mascots` character in its current mood and style) into a
/// `size_px × size_px` PNG for a native `NSMenuItem`.
pub(crate) fn render_intern_icon_png(
    avatar: &InternAvatar,
    avatar_image: Option<&str>,
    mood: Mood,
    style: MascotStyle,
    size_px: u32,
) -> Option<Vec<u8>> {
    if let Some(url) = avatar_image
        && let Some(png) = render_custom_avatar_png(url, size_px)
    {
        return Some(png);
    }
    let mut pixmap = Pixmap::new(size_px, size_px)?;
    let (mascot, color) = intern_mascots::resolve(avatar);
    let pose = intern_mascots::still_pose(mascot, Act::from(mood));
    let layers = intern_mascots::draw(&pose, color.body);
    let layers: Vec<_> = match style {
        MascotStyle::Flat => layers,
        MascotStyle::Solid => layers.into_iter().flat_map(|l| l.shaded()).collect(),
    };
    let side = size_px as f32;
    let unit = side / SIDE as f32;
    let center = side * 0.5;

    for layer in layers {
        let Some(path) = build_layer_path(&layer, center, unit) else {
            continue;
        };
        let r = ((layer.color >> 16) & 0xff) as u8;
        let g = ((layer.color >> 8) & 0xff) as u8;
        let b = (layer.color & 0xff) as u8;
        let a = (layer.alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color(Color::from_rgba8(r, g, b, a));
        pixmap.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    pixmap.encode_png().ok()
}

/// Render a clean status dot icon for a Thread row in the status bar menu.
pub(crate) fn render_thread_icon_png(status: ChatIndicator, size_px: u32) -> Option<Vec<u8>> {
    let mut pixmap = Pixmap::new(size_px, size_px)?;
    let center = size_px as f32 * 0.5;
    let (core, halo) = match status {
        ChatIndicator::Working => (
            Color::from_rgba8(79, 139, 255, 255),
            Some(Color::from_rgba8(79, 139, 255, 68)),
        ),
        ChatIndicator::AwaitingInput => (
            Color::from_rgba8(245, 166, 35, 255),
            Some(Color::from_rgba8(245, 166, 35, 68)),
        ),
        ChatIndicator::Completed => (
            Color::from_rgba8(52, 199, 89, 255),
            Some(Color::from_rgba8(52, 199, 89, 64)),
        ),
        ChatIndicator::Errored => (
            Color::from_rgba8(255, 69, 58, 255),
            Some(Color::from_rgba8(255, 69, 58, 68)),
        ),
        ChatIndicator::Idle => (Color::from_rgba8(152, 152, 162, 145), None),
    };

    if let Some(halo_color) = halo
        && let Some(halo_path) = PathBuilder::from_circle(center, center, size_px as f32 * 0.34)
    {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color(halo_color);
        pixmap.fill_path(
            &halo_path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    let dot_radius = if matches!(status, ChatIndicator::Idle) {
        size_px as f32 * 0.16
    } else {
        size_px as f32 * 0.19
    };
    if let Some(dot_path) = PathBuilder::from_circle(center, center, dot_radius) {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color(core);
        pixmap.fill_path(
            &dot_path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    pixmap.encode_png().ok()
}

fn render_custom_avatar_png(url: &str, size_px: u32) -> Option<Vec<u8>> {
    if !avatar_image_ok(url) {
        return None;
    }
    let (_, encoded) = url.split_once(";base64,")?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()?;
    let img = image::load_from_memory(&bytes).ok()?;
    let resized = img
        .resize_to_fill(size_px, size_px, image::imageops::FilterType::Lanczos3)
        .to_rgba8();

    let mut pixmap = Pixmap::new(size_px, size_px)?;
    for (dst, src) in pixmap.pixels_mut().iter_mut().zip(resized.pixels()) {
        let [r, g, b, a] = src.0;
        let af = f32::from(a) / 255.0;
        let pr = (f32::from(r) * af).round() as u8;
        let pg = (f32::from(g) * af).round() as u8;
        let pb = (f32::from(b) * af).round() as u8;
        *dst = PremultipliedColorU8::from_rgba(pr, pg, pb, a)?;
    }

    // Apply rounded-square mask matching InternFace (`radius = size * 0.2`).
    let mut mask = Mask::new(size_px, size_px)?;
    let side = size_px as f32;
    let radius = side * 0.22;
    let clip = rounded_rect_path(side, side, radius)?;
    mask.fill_path(&clip, FillRule::Winding, true, Transform::identity());
    pixmap.apply_mask(&mask);

    pixmap.encode_png().ok()
}

fn build_layer_path(
    layer: &intern_mascots::Layer,
    center: f32,
    unit: f32,
) -> Option<tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    let to_xy = |(x, y): (f64, f64)| (center + x as f32 * unit, center + y as f32 * unit);
    for step in layer.steps() {
        match step {
            Step::Move(p) => {
                let (x, y) = to_xy(p);
                pb.move_to(x, y);
            }
            Step::Line(p) => {
                let (x, y) = to_xy(p);
                pb.line_to(x, y);
            }
            Step::Curve(a, b, p) => {
                let (ax, ay) = to_xy(a);
                let (bx, by) = to_xy(b);
                let (px, py) = to_xy(p);
                pb.cubic_to(ax, ay, bx, by, px, py);
            }
        }
    }
    pb.close();
    pb.finish()
}

fn rounded_rect_path(w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w * 0.5).min(h * 0.5);
    // Cubic Bézier approximation of a quarter circle.
    let k = r * 0.552_284_8;
    let mut pb = PathBuilder::new();
    pb.move_to(r, 0.0);
    pb.line_to(w - r, 0.0);
    pb.cubic_to(w - r + k, 0.0, w, r - k, w, r);
    pb.line_to(w, h - r);
    pb.cubic_to(w, h - r + k, w - r + k, h, w - r, h);
    pb.line_to(r, h);
    pb.cubic_to(r - k, h, 0.0, h - r + k, 0.0, h - r);
    pb.line_to(0.0, r);
    pb.cubic_to(0.0, r - k, r - k, 0.0, r, 0.0);
    pb.close();
    pb.finish()
}

#[cfg(all(target_os = "macos", not(test)))]
mod macos {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    use futures::channel::mpsc;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{
        AnyThread, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class,
        msg_send, sel,
    };
    use objc2_app_kit::{
        NSEventModifierFlags, NSImage, NSMenu, NSMenuDelegate, NSMenuItem, NSStatusBar,
        NSStatusItem, NSVariableStatusItemLength,
    };
    use objc2_foundation::{NSData, NSObject, NSObjectProtocol, NSSize, NSString};
    use zuse_protocol::ChatIndicator;
    use zuse_protocol::presentation::intern_mascots::MascotStyle;

    use super::{
        ICON_PT, ICON_PX, KeyEquivalent, StatusBarAction, StatusBarSnapshot, StatusIntern,
        StatusThread, parse_key_equivalent, render_intern_icon_png, render_template_icon_png,
        render_thread_icon_png,
    };

    type InternIconKey = (String, String, Option<String>, u8, bool);
    type RowTarget = (Option<gpui::WindowId>, String, String);

    struct TargetState {
        tx: mpsc::UnboundedSender<StatusBarAction>,
        snapshot: RefCell<StatusBarSnapshot>,
        dirty: Cell<bool>,
        /// Intern targets matching the currently populated `NSMenuItem` tags.
        menu_interns: RefCell<Vec<RowTarget>>,
        /// Thread targets matching the currently populated `NSMenuItem` tags.
        menu_threads: RefCell<Vec<RowTarget>>,
        /// Cached `NSImage`s for Intern rows so opening the menu stays instant.
        intern_icon_cache: RefCell<HashMap<InternIconKey, Retained<NSImage>>>,
        /// Cached `NSImage`s for Thread status dots.
        thread_icon_cache: RefCell<HashMap<u8, Retained<NSImage>>>,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "ZuseStatusBarTarget"]
        #[ivars = TargetState]
        struct StatusBarTarget;

        unsafe impl NSObjectProtocol for StatusBarTarget {}

        unsafe impl NSMenuDelegate for StatusBarTarget {
            #[unsafe(method(menuNeedsUpdate:))]
            fn menu_needs_update(&self, menu: &NSMenu) {
                self.rebuild_if_needed(menu);
            }
        }

        impl StatusBarTarget {
            #[unsafe(method(captureAppshot:))]
            fn capture_appshot(&self, _sender: Option<&AnyObject>) {
                let _ = self.ivars().tx.unbounded_send(StatusBarAction::CaptureAppshot);
            }

            #[unsafe(method(openIntern:))]
            fn open_intern(&self, sender: Option<&NSMenuItem>) {
                let Some(item) = sender else {
                    return;
                };
                let index = item.tag();
                if index < 0 {
                    return;
                }
                let target = self
                    .ivars()
                    .menu_interns
                    .borrow()
                    .get(index as usize)
                    .cloned();
                if let Some((window_id, computer_key, chat_id)) = target {
                    let _ = self.ivars().tx.unbounded_send(StatusBarAction::OpenIntern {
                        window_id,
                        computer_key,
                        chat_id,
                    });
                }
            }

            #[unsafe(method(openThread:))]
            fn open_thread(&self, sender: Option<&NSMenuItem>) {
                let Some(item) = sender else {
                    return;
                };
                let index = item.tag();
                if index < 0 {
                    return;
                }
                let target = self
                    .ivars()
                    .menu_threads
                    .borrow()
                    .get(index as usize)
                    .cloned();
                if let Some((window_id, computer_key, chat_id)) = target {
                    let _ = self.ivars().tx.unbounded_send(StatusBarAction::OpenThread {
                        window_id,
                        computer_key,
                        chat_id,
                    });
                }
            }

            #[unsafe(method(openZuse:))]
            fn open_zuse(&self, _sender: Option<&AnyObject>) {
                let _ = self.ivars().tx.unbounded_send(StatusBarAction::OpenApp);
            }

            #[unsafe(method(openSettings:))]
            fn open_settings(&self, _sender: Option<&AnyObject>) {
                let _ = self.ivars().tx.unbounded_send(StatusBarAction::OpenSettings);
            }

            #[unsafe(method(quitApp:))]
            fn quit_app(&self, _sender: Option<&AnyObject>) {
                let _ = self.ivars().tx.unbounded_send(StatusBarAction::Quit);
            }
        }
    );

    impl StatusBarTarget {
        fn new(
            mtm: MainThreadMarker,
            tx: mpsc::UnboundedSender<StatusBarAction>,
        ) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(TargetState {
                tx,
                snapshot: RefCell::new(StatusBarSnapshot::default()),
                dirty: Cell::new(true),
                menu_interns: RefCell::new(Vec::new()),
                menu_threads: RefCell::new(Vec::new()),
                intern_icon_cache: RefCell::new(HashMap::new()),
                thread_icon_cache: RefCell::new(HashMap::new()),
            });
            unsafe { msg_send![super(this), init] }
        }

        fn update_snapshot(&self, next: StatusBarSnapshot) {
            let mut current = self.ivars().snapshot.borrow_mut();
            if *current == next {
                return;
            }
            *current = next;
            self.ivars().dirty.set(true);
        }

        fn rebuild_if_needed(&self, menu: &NSMenu) {
            if !self.ivars().dirty.replace(false) {
                return;
            }
            let mtm = MainThreadMarker::from(self);
            let snapshot = self.ivars().snapshot.borrow().clone();
            menu.removeAllItems();

            // 1. Top quick action: Capture Appshot… gated on the Appshots setting.
            let appshot_eq = snapshot
                .appshots_enabled
                .then(|| {
                    snapshot
                        .appshot_shortcut
                        .as_deref()
                        .and_then(parse_key_equivalent)
                })
                .flatten();
            let appshot_item = self.make_item(
                mtm,
                "Capture Appshot…",
                sel!(captureAppshot:),
                appshot_eq.as_ref(),
            );
            appshot_item.setEnabled(snapshot.appshots_enabled);
            menu.addItem(&appshot_item);
            menu.addItem(&NSMenuItem::separatorItem(mtm));

            // 2. Listed Interns with their real mascots / avatars.
            let mut intern_targets = Vec::with_capacity(snapshot.interns.len());
            if !snapshot.interns.is_empty() {
                menu.addItem(&make_section_header(mtm, "Interns"));
                for (index, intern) in snapshot.interns.iter().enumerate() {
                    let item = self.make_intern_item(mtm, intern, index, snapshot.mascot_style);
                    menu.addItem(&item);
                    intern_targets.push((
                        intern.window_id,
                        intern.computer_key.clone(),
                        intern.chat_id.clone(),
                    ));
                }
                menu.addItem(&NSMenuItem::separatorItem(mtm));
            }
            *self.ivars().menu_interns.borrow_mut() = intern_targets;

            // 3. Recent & active Threads with live status dots.
            let mut thread_targets = Vec::with_capacity(snapshot.threads.len());
            if !snapshot.threads.is_empty() {
                menu.addItem(&make_section_header(mtm, "Threads"));
                for (index, thread) in snapshot.threads.iter().enumerate() {
                    let item = self.make_thread_item(mtm, thread, index);
                    menu.addItem(&item);
                    thread_targets.push((
                        thread.window_id,
                        thread.computer_key.clone(),
                        thread.chat_id.clone(),
                    ));
                }
                menu.addItem(&NSMenuItem::separatorItem(mtm));
            }
            *self.ivars().menu_threads.borrow_mut() = thread_targets;

            // 4. Open Zuse & Settings… (⌘,)
            let open_item = self.make_item(mtm, "Open Zuse", sel!(openZuse:), None);
            menu.addItem(&open_item);

            let settings_eq = KeyEquivalent {
                key: ",".to_owned(),
                control: false,
                option: false,
                shift: false,
                command: true,
            };
            let settings_item =
                self.make_item(mtm, "Settings…", sel!(openSettings:), Some(&settings_eq));
            menu.addItem(&settings_item);
            menu.addItem(&NSMenuItem::separatorItem(mtm));

            // 5. Quit
            let quit_item = self.make_item(mtm, "Quit", sel!(quitApp:), None);
            menu.addItem(&quit_item);
        }

        fn make_item(
            &self,
            mtm: MainThreadMarker,
            title: &str,
            action: objc2::runtime::Sel,
            key_eq: Option<&KeyEquivalent>,
        ) -> Retained<NSMenuItem> {
            let title = NSString::from_str(title);
            let key = NSString::from_str(key_eq.map_or("", |eq| eq.key.as_str()));
            let item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &title,
                    Some(action),
                    &key,
                )
            };
            unsafe {
                item.setTarget(Some(self));
            }
            if let Some(eq) = key_eq {
                item.setKeyEquivalentModifierMask(modifier_flags(eq));
            } else {
                item.setKeyEquivalentModifierMask(NSEventModifierFlags::empty());
            }
            item
        }

        fn make_intern_item(
            &self,
            mtm: MainThreadMarker,
            intern: &StatusIntern,
            index: usize,
            style: MascotStyle,
        ) -> Retained<NSMenuItem> {
            let item = self.make_item(mtm, &intern.name, sel!(openIntern:), None);
            item.setTag(index as isize);
            if let Some(image) = self.intern_image(intern, style) {
                item.setImage(Some(&image));
            }
            item
        }

        fn make_thread_item(
            &self,
            mtm: MainThreadMarker,
            thread: &StatusThread,
            index: usize,
        ) -> Retained<NSMenuItem> {
            let item = self.make_item(mtm, &thread.title, sel!(openThread:), None);
            item.setTag(index as isize);
            if let Some(image) = self.thread_image(thread.status) {
                item.setImage(Some(&image));
            }
            item
        }

        fn intern_image(
            &self,
            intern: &StatusIntern,
            style: MascotStyle,
        ) -> Option<Retained<NSImage>> {
            let key = (
                intern.avatar.mascot.clone(),
                intern.avatar.color.clone(),
                intern.avatar_image.clone(),
                intern.mood as u8,
                matches!(style, MascotStyle::Solid),
            );
            if let Some(cached) = self.ivars().intern_icon_cache.borrow().get(&key) {
                return Some(cached.clone());
            }
            let png = render_intern_icon_png(
                &intern.avatar,
                intern.avatar_image.as_deref(),
                intern.mood,
                style,
                ICON_PX,
            )?;
            let image = ns_image_from_png(&png, ICON_PT, false)?;
            let mut cache = self.ivars().intern_icon_cache.borrow_mut();
            if cache.len() >= 128 {
                cache.clear();
            }
            cache.insert(key, image.clone());
            Some(image)
        }

        fn thread_image(&self, status: ChatIndicator) -> Option<Retained<NSImage>> {
            let key = status as u8;
            if let Some(cached) = self.ivars().thread_icon_cache.borrow().get(&key) {
                return Some(cached.clone());
            }
            let png = render_thread_icon_png(status, ICON_PX)?;
            let image = ns_image_from_png(&png, ICON_PT, false)?;
            self.ivars()
                .thread_icon_cache
                .borrow_mut()
                .insert(key, image.clone());
            Some(image)
        }
    }

    /// Native macOS 14+ `+[NSMenuItem sectionHeaderWithTitle:]`, falling back to
    /// a disabled label item on older macOS releases.
    fn make_section_header(mtm: MainThreadMarker, title: &str) -> Retained<NSMenuItem> {
        let title = NSString::from_str(title);
        let cls = NSMenuItem::class();
        let has_section_header: bool =
            unsafe { msg_send![cls, respondsToSelector: sel!(sectionHeaderWithTitle:)] };
        if has_section_header {
            let item: Option<Retained<NSMenuItem>> =
                unsafe { msg_send![cls, sectionHeaderWithTitle: &*title] };
            if let Some(item) = item {
                return item;
            }
        }
        let empty = NSString::from_str("");
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &title,
                None,
                &empty,
            )
        };
        item.setEnabled(false);
        item
    }

    struct StatusBarHandle {
        _item: Retained<NSStatusItem>,
        _menu: Retained<NSMenu>,
        target: Retained<StatusBarTarget>,
    }

    thread_local! {
        static HANDLE: RefCell<Option<StatusBarHandle>> = const { RefCell::new(None) };
    }

    pub(super) fn init(tx: mpsc::UnboundedSender<StatusBarAction>) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        HANDLE.with_borrow_mut(|slot| {
            if slot.is_some() {
                return;
            }
            let status_bar = NSStatusBar::systemStatusBar();
            let item = status_bar.statusItemWithLength(NSVariableStatusItemLength);
            if let Some(button) = item.button(mtm) {
                if let Some(png) = render_template_icon_png(ICON_PX)
                    && let Some(image) = ns_image_from_png(&png, ICON_PT, true)
                {
                    button.setImage(Some(&image));
                } else {
                    button.setTitle(&NSString::from_str("Z"));
                }
                button.setToolTip(Some(&NSString::from_str("Zuse")));
            }
            let target = StatusBarTarget::new(mtm, tx);
            let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("Zuse"));
            menu.setAutoenablesItems(false);
            menu.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(&*target)));
            target.rebuild_if_needed(&menu);
            item.setMenu(Some(&menu));
            *slot = Some(StatusBarHandle {
                _item: item,
                _menu: menu,
                target,
            });
        });
    }

    pub(super) fn sync(snapshot: StatusBarSnapshot) {
        HANDLE.with_borrow(|slot| {
            if let Some(handle) = slot {
                handle.target.update_snapshot(snapshot);
            }
        });
    }

    fn modifier_flags(eq: &KeyEquivalent) -> NSEventModifierFlags {
        let mut flags = NSEventModifierFlags::empty();
        if eq.control {
            flags |= NSEventModifierFlags::Control;
        }
        if eq.option {
            flags |= NSEventModifierFlags::Option;
        }
        if eq.shift {
            flags |= NSEventModifierFlags::Shift;
        }
        if eq.command {
            flags |= NSEventModifierFlags::Command;
        }
        flags
    }

    fn ns_image_from_png(png: &[u8], size_pt: f64, template: bool) -> Option<Retained<NSImage>> {
        let data = NSData::with_bytes(png);
        let image = NSImage::initWithData(NSImage::alloc(), &data)?;
        image.setSize(NSSize::new(size_pt, size_pt));
        image.setTemplate(template);
        Some(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_key_equivalent_maps_appshot_shortcuts() {
        let eq = parse_key_equivalent("ctrl-alt-space").expect("default macOS appshot combo");
        assert_eq!(
            eq,
            KeyEquivalent {
                key: " ".to_owned(),
                control: true,
                option: true,
                shift: false,
                command: false,
            }
        );

        let eq = parse_key_equivalent("alt-space").expect("option-space combo");
        assert_eq!(
            eq,
            KeyEquivalent {
                key: " ".to_owned(),
                control: false,
                option: true,
                shift: false,
                command: false,
            }
        );

        let eq = parse_key_equivalent("ctrl-insert").expect("ctrl-insert combo");
        assert_eq!(
            eq,
            KeyEquivalent {
                key: "\u{f727}".to_owned(),
                control: true,
                option: false,
                shift: false,
                command: false,
            }
        );

        let eq = parse_key_equivalent("ctrl-f5").expect("ctrl-f5 combo");
        assert_eq!(
            eq,
            KeyEquivalent {
                key: "\u{f708}".to_owned(),
                control: true,
                option: false,
                shift: false,
                command: false,
            }
        );

        let eq = parse_key_equivalent("alt-f1").expect("alt-f1 combo");
        assert_eq!(eq.key, "\u{f704}");
        let eq = parse_key_equivalent("cmd-f20").expect("cmd-f20 combo");
        assert_eq!(eq.key, "\u{f717}");

        assert!(parse_key_equivalent("not-a-valid-shortcut").is_none());
    }

    #[test]
    fn sort_and_limit_threads_breaks_status_ties_by_global_recency() {
        use chrono::TimeZone;
        let t0 = chrono::Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap();
        let t1 = chrono::Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();
        let t2 = chrono::Utc.with_ymd_and_hms(2026, 1, 1, 11, 0, 0).unwrap();
        let t3 = chrono::Utc.with_ymd_and_hms(2026, 1, 1, 12, 0, 0).unwrap();

        let make = |computer: &str, id: &str, status: ChatIndicator| StatusThread {
            window_id: None,
            computer_key: computer.to_owned(),
            chat_id: id.to_owned(),
            title: id.to_owned(),
            status,
        };

        let sorted = sort_and_limit_threads(vec![
            (t1, make("local", "local-older-idle", ChatIndicator::Idle)),
            (t3, make("cloud", "cloud-newest-idle", ChatIndicator::Idle)),
            (t2, make("cloud", "cloud-working", ChatIndicator::Working)),
            (
                t1,
                make("local", "local-awaiting", ChatIndicator::AwaitingInput),
            ),
            (t2, make("local", "local-mid-idle", ChatIndicator::Idle)),
            (t0, make("cloud", "cloud-oldest-idle", ChatIndicator::Idle)),
        ]);

        let ids: Vec<&str> = sorted.iter().map(|t| t.chat_id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "local-awaiting",
                "cloud-working",
                "cloud-newest-idle",
                "local-mid-idle",
                "local-older-idle",
            ]
        );
    }

    #[test]
    fn format_thread_title_truncates_and_defaults() {
        assert_eq!(format_thread_title(None), "Untitled thread");
        assert_eq!(format_thread_title(Some("   ")), "Untitled thread");
        assert_eq!(
            format_thread_title(Some("Fix mobile nav")),
            "Fix mobile nav"
        );
        let long = "Investigate why cloud computer reconnects drop active terminal panes";
        let formatted = format_thread_title(Some(long));
        assert!(formatted.ends_with('…'));
        assert!(formatted.chars().count() <= MAX_THREAD_TITLE_CHARS + 1);
    }

    #[test]
    fn template_icon_renders_zuse_logo_png() {
        let png = render_template_icon_png(ICON_PX).expect("template icon png");
        let img = image::load_from_memory(&png)
            .expect("decode template png")
            .to_rgba8();
        assert_eq!(img.dimensions(), (ICON_PX, ICON_PX));

        let opaque = img.pixels().filter(|p| p.0[3] > 200).count();
        let transparent = img.pixels().filter(|p| p.0[3] == 0).count();
        assert!(
            opaque > 80,
            "expected solid Zuse logo silhouette, got {opaque} opaque px"
        );
        assert!(
            transparent > 100,
            "expected transparent margin around Zuse logo, got {transparent} px"
        );
    }

    #[test]
    fn intern_mascot_icon_renders_colored_png_in_both_styles() {
        let avatar = intern_mascots::default_avatar("intern-cmo");
        for style in [MascotStyle::Flat, MascotStyle::Solid] {
            let png = render_intern_icon_png(&avatar, None, Mood::Awake, style, ICON_PX)
                .expect("colored mascot png");
            let img = image::load_from_memory(&png)
                .expect("decode mascot png")
                .to_rgba8();
            assert_eq!(img.dimensions(), (ICON_PX, ICON_PX));
            let visible = img.pixels().filter(|p| p.0[3] > 200).count();
            assert!(
                visible > 100,
                "expected visible mascot pixels for {style:?}"
            );
        }
    }

    #[test]
    fn thread_status_icons_render_for_all_indicators() {
        for status in [
            ChatIndicator::Working,
            ChatIndicator::AwaitingInput,
            ChatIndicator::Completed,
            ChatIndicator::Errored,
            ChatIndicator::Idle,
        ] {
            let png = render_thread_icon_png(status, ICON_PX).expect("thread status png");
            let img = image::load_from_memory(&png)
                .expect("decode thread status png")
                .to_rgba8();
            assert_eq!(img.dimensions(), (ICON_PX, ICON_PX));
            let visible = img.pixels().filter(|p| p.0[3] > 100).count();
            assert!(visible > 20, "expected visible dot for {status:?}");
        }
    }

    #[test]
    fn custom_avatar_image_renders_rounded_png() {
        let src = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 120, 20, 255]));
        let mut raw = Vec::new();
        src.write_to(&mut std::io::Cursor::new(&mut raw), image::ImageFormat::Png)
            .expect("encode test png");
        let data_url = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&raw)
        );
        let avatar = intern_mascots::default_avatar("intern-photo");
        let png = render_intern_icon_png(
            &avatar,
            Some(&data_url),
            Mood::Awake,
            MascotStyle::Flat,
            ICON_PX,
        )
        .expect("custom avatar png");
        let img = image::load_from_memory(&png)
            .expect("decode custom png")
            .to_rgba8();
        assert_eq!(img.dimensions(), (ICON_PX, ICON_PX));
        assert_eq!(img.get_pixel(0, 0).0[3], 0);
        let center = img.get_pixel(ICON_PX / 2, ICON_PX / 2).0;
        assert_eq!(center[3], 255);
        assert!(center[0] > 200 && center[1] > 80);
    }
}
