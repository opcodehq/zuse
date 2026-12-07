//! Embedded Hugeicons controls and provider brand assets.
//! The shared icon crate selects licensed solid assets when configured and
//! bundles the free set otherwise. File-identity glyphs keep their own theme.

use std::{
    borrow::Cow,
    sync::{Arc, OnceLock},
};

use gpui::{
    AssetSource, Div, Hsla, ParentElement as _, Result, SharedString, Styled as _, Svg, div, px,
    svg,
};

macro_rules! icon_assets {
    ($(($const_name:ident, $path:literal)),+ $(,)?) => {
        $(pub const $const_name: &str = concat!("icons/", $path, ".svg");)+

        /// Serves the embedded control icons to gpui's SVG renderer.
        struct ControlAssets;

        impl AssetSource for ControlAssets {
            fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
                Ok(match path {
                    $(concat!("icons/", $path, ".svg") => Some(Cow::Borrowed(
                        include_bytes!(concat!("../assets/icons/", $path, ".svg")).as_slice(),
                    )),)+
                    _ => None,
                })
            }

            fn list(&self, path: &str) -> Result<Vec<SharedString>> {
                let all = [$(concat!("icons/", $path, ".svg")),+];
                Ok(all
                    .iter()
                    .filter(|p| p.starts_with(path))
                    .map(|p| SharedString::from(*p))
                    .collect())
            }
        }
    };
}

icon_assets![
    // Slack's full-colour mark; render with `img`, not `icon`.
    (SLACK_MARK, "slack-mark"),
    (PROJECT_DEFAULT, "project-default"),
    (REMOTE_SERVER, "remote-server"),
    (FAST_TIER, "fast-tier"),
    (FAST_TIER_BOLD, "fast-tier-bold"),
    (MONITOR, "monitor"),
    (SUN, "sun"),
    (MOON, "moon"),
    (GLOBE, "globe"),
    (LAPTOP, "laptop"),
    (PEN_NEW_SQUARE, "pen-new-square"),
    (SORT, "sort"),
    (MORE_HORIZONTAL, "more-horizontal"),
    (SORT_VERTICAL, "sort-vertical"),
    (DRAG_HANDLE, "drag-handle"),
    (QUEUE_DRAG_HANDLE, "queue-drag-handle"),
    (QUEUE_SEND, "queue-send"),
    (QUEUE_CHECK, "queue-check"),
    (QUEUE_CLOSE, "queue-close"),
    (QUEUE_PAPERCLIP, "queue-paperclip"),
    (CLOCK_CIRCLE, "clock-circle"),
    // A thread's earlier conversations (the tab strip's history menu) and
    // the counter-clockwise arrow that reopens one.
    (HISTORY, "history"),
    (BOOKMARK, "bookmark"),
    (RESTORE, "restore"),
    (CALENDAR, "calendar"),
    (LIST, "list"),
    (FOLDER_WITH_FILES, "folder-with-files"),
    (FILE_TREE, "file-tree"),
    (FOLDER_TREE, "folder-tree"),
    (FLOPPY_DISK, "floppy-disk"),
    (FOLDER, "folder"),
    (FOLDER_OPEN, "folder-open"),
    (FOLDER_ADD, "folder-add"),
    // Lucide's panel-bottom: the bottom terminal dock toggle.
    (PANEL_BOTTOM, "panel-bottom"),
    // The fork action's split-arrow glyph (a branch that leaves the line).
    (FORK, "fork-split"),
    (GIT_BRANCH, "git-lane-branch"),
    (GIT_COMPARE, "git-compare"),
    (PULL_REQUEST, "git-lane-pr"),
    (WORKTREE, "worktree"),
    (PLUS, "plus"),
    (ARROW_LEFT, "arrow-left"),
    (ARROW_RIGHT, "arrow-right"),
    (ALT_ARROW_DOWN, "alt-arrow-down"),
    (ALT_ARROW_UP, "alt-arrow-up"),
    (ALT_ARROW_LEFT, "alt-arrow-left"),
    (ALT_ARROW_RIGHT, "alt-arrow-right"),
    (PULL_REQUEST_DRAFT, "git-lane-pr-draft"),
    (PULL_REQUEST_CLOSED, "git-lane-pr-closed"),
    (GIT_MERGE, "git-lane-merge"),
    (CLOUD, "cloud"),
    (DITHER_CLOUD, "cloud-dither"),
    (STATUS_QUESTION, "status-question"),
    (STATUS_PERMISSION, "status-permission"),
    (STATUS_PLAN, "status-plan"),
    (STATUS_QUEUED, "status-queued"),
    (STATUS_FAILED, "status-failed"),
    (GIT_STATE_BRANCH, "git-state-branch"),
    (GIT_STATE_OPEN, "git-state-open"),
    (GIT_STATE_DRAFT, "git-state-draft"),
    (GIT_STATE_REVIEW, "git-state-review"),
    (GIT_STATE_MERGED, "git-state-merged"),
    (GIT_STATE_CLOSED, "git-state-closed"),
    (DITHER_PLUS, "dither-plus"),
    (DITHER_SEND, "dither-send"),
    (DITHER_MIC, "dither-mic"),
    (DITHER_FOLDER, "dither-folder"),
    (DITHER_BOOKMARK, "dither-bookmark"),
    (DITHER_BOLT, "dither-bolt"),
    (DITHER_FLAG, "dither-flag"),
    (DITHER_BRANCH, "dither-branch"),
    (DITHER_TERMINAL, "dither-term"),
    (DITHER_NOTE, "dither-note"),
    (DITHER_SEARCH, "dither-search"),
    (DITHER_GEAR, "dither-gear"),
    (DITHER_CLOUD_FILLED, "dither-cloud"),
    (DITHER_CHAT, "dither-chat"),
    (DITHER_PLUG, "dither-plug"),
    (DITHER_LOCK, "dither-lock"),
    (DITHER_BELL, "dither-bell"),
    (DITHER_KEY, "dither-key"),
    (DITHER_KEYBOARD, "dither-keyboard"),
    (DITHER_MONITOR, "dither-monitor"),
    (DITHER_SLIDERS, "dither-sliders"),
    (DITHER_ARCHIVE, "dither-archive"),
    (DITHER_PEN, "dither-pen"),
    (DITHER_DOCUMENT, "dither-doc"),
    (DITHER_QR, "dither-qr"),
    (TAG, "tag"),
    (KEY_MINIMALISTIC, "key-minimalistic"),
    (KEYBOARD, "keyboard"),
    (ARROW_UP, "arrow-up"),
    (SEND, "send"),
    (ARROW_DOWN, "arrow-down"),
    (ARROW_UP_RIGHT, "arrow-up-right"),
    (RETURN, "return"),
    (EXPAND_ARROWS, "expand-arrows"),
    (COLLAPSE_ARROWS, "collapse-arrows"),
    (FOLD_VERTICAL, "fold-vertical"),
    (SPLIT_COLUMNS, "split-columns"),
    (WRAP_TEXT, "wrap-text"),
    // Review toolbar set: one stroke weight, open forms, no filled plates.
    (DIFF_STACKED, "diff-stacked"),
    (DIFF_SPLIT, "diff-split"),
    (DIFF_COLLAPSE_ALL, "diff-collapse-all"),
    (DIFF_EXPAND_ALL, "diff-expand-all"),
    (DIFF_PLUS_MINUS, "diff-plus-minus"),
    (DIFF_WRAP, "diff-wrap"),
    (DIFF_COPY, "diff-copy"),
    (DIFF_TURN, "diff-turn"),
    (SMARTPHONE, "smartphone"),
    (DEVICE_HOME, "device-home"),
    (DEVICE_CAMERA, "device-camera"),
    (DEVICE_RECENTS, "device-recents"),
    (ARCHIVE_UP_MINIMALISTIC, "archive-up-minimalistic"),
    (REFRESH, "refresh"),
    (RESTART, "restart"),
    (ADD_CIRCLE, "add-circle"),
    (TUNING, "tuning"),
    (EYE, "eye"),
    (EYE_CLOSED, "eye-closed"),
    (PAPERCLIP, "paperclip"),
    (PIN, "pin"),
    (PEN, "pen"),
    (ARCHIVE_MINIMALISTIC, "archive-minimalistic"),
    (TRASH_BIN_MINIMALISTIC, "trash-bin-minimalistic"),
    (SETTINGS, "settings"),
    (SETTINGS_MINIMALISTIC, "settings-minimalistic"),
    (LOGOUT_2, "logout-2"),
    (MAGNIFER, "magnifer"),
    (PALETTE_SEARCH, "palette-search"),
    (COMMAND, "command"),
    (DOCUMENT, "document"),
    (DOCUMENT_ADD, "document-add"),
    (FILE_CODE, "file-code"),
    (FILE_STYLE, "file-style"),
    (FILE_DATA, "file-data"),
    (FILE_MARKDOWN, "file-markdown"),
    (FILE_IMAGE, "file-image"),
    (GALLERY, "gallery"),
    (GLOBAL, "global"),
    (CHECKLIST, "checklist"),
    (WIDGET, "widget"),
    (MAGIC_STICK_3, "magic-stick-3"),
    (WIFI_OFF, "wifi-off"),
    // Composer tray notices: the drop target, a usage limit, a failed run.
    (UPLOAD, "upload"),
    (DASHBOARD_SPEED, "dashboard-speed"),
    (ALERT_CIRCLE, "alert-circle"),
    (CLOSE_CIRCLE, "close-circle"),
    (INFO_CIRCLE, "info-circle"),
    (DANGER_TRIANGLE, "danger-triangle"),
    (CHAT_ROUND_LINE, "chat-round-line"),
    (BOT, "bot"),
    (TOOL_THINKING, "tool-thinking"),
    (TOOL_EDIT, "tool-edit"),
    (TOOL_AGENT, "tool-agent"),
    (TOOL_WEB, "tool-web"),
    (TOOL_TODO, "tool-todo"),
    (TOOL_GENERIC, "tool-generic"),
    (TOOL_ZAPPER, "tool-zapper"),
    (BELL, "bell"),
    (VOLUME_LOUD, "volume-loud"),
    (MICROPHONE, "microphone"),
    (MICROPHONE_OFF, "microphone-off"),
    (PHONE_HANG_UP, "phone-hang-up"),
    (TERMINAL, "terminal"),
    (CLOSE, "close"),
    (WINDOW_MINIMIZE, "window-minimize"),
    (WINDOW_MAXIMIZE, "window-maximize"),
    (WINDOW_RESTORE, "window-restore"),
    (HARD_DRIVE, "hard-drive"),
    (HOME, "home"),
    (STOP, "stop"),
    (CHECK, "check"),
    (COPY, "copy"),
    (ACTION_PLAY, "action-play"),
    (ACTION_TEST, "action-test"),
    (ACTION_LINT, "action-lint"),
    (ACTION_CONFIGURE, "action-configure"),
    (ACTION_BUILD, "action-build"),
    (ACTION_DEBUG, "action-debug"),
    (STAR, "star"),
    (STAR_BOLD, "star-bold"),
    (MODEL_FAVORITE_FILLED, "model-favorite-filled"),
    (ZUSE_LOGO, "zuse-logo"),
    (CLAUDE_MARK, "claude-mark"),
    (OPENAI_MARK, "openai-mark"),
    (CODEX_MARK, "codex-mark"),
    (CURSOR_MARK, "cursor-mark"),
    (DEVIN_MARK, "devin-mark"),
    (GROK_MARK, "grok-mark"),
    (GEMINI_MARK, "gemini-mark"),
    (KIRO_MARK, "kiro-mark"),
    (HERMES_MARK, "hermes-mark"),
    (PI_MARK, "pi-mark"),
    (OMP_MARK, "omp-mark"),
    (MUSE_MARK, "muse-mark"),
    (OPENCODE_MARK, "opencode-mark"),
    (ANTIGRAVITY_MARK, "antigravity-mark"),
    // Site marks for compact links (`site_links`), drawn in one tint.
    (SITE_GITHUB, "site-github"),
    (CLOUD_BOXD, "cloud-boxd"),
    (CHECK_CIRCLE, "check-circle"),
    (CHECK_CIRCLE_FILLED, "check-circle-filled"),
    (CLOSE_CIRCLE_FILLED, "close-circle-filled"),
    (ALERT_CIRCLE_FILLED, "alert-circle-filled"),
    (HALF_CIRCLE_FILLED, "half-circle-filled"),
    (CHAT_FILLED, "chat-filled"),
    (SITE_GITLAB, "site-gitlab"),
    (SITE_FIGMA, "site-figma"),
    (SITE_NOTION, "site-notion"),
    (SITE_LINEAR, "site-linear"),
    // A skill chip's stacked-block mark.
    (SKILL, "skill"),
    // Zuse's own agent mark: a pixel-stepped face with square eyes and an
    // antenna stub, for subagents and agent hand-offs.
    (AGENT, "agent"),
];

pub const BROWSER_SELECT: &str = "icons/browser-select.svg";
pub const BROWSER_CODE: &str = "icons/browser-code.svg";
pub const BROWSER_LINK: &str = "icons/link.svg";
pub const BROWSER_COOKIE: &str = "icons/browser-cookie.svg";
pub const BROWSER_BRUSH: &str = "icons/browser-brush.svg";
pub const BROWSER_CAMERA: &str = "icons/browser-camera.svg";

pub const SETTINGS_GENERAL: &str = "icons/settings-general.svg";
pub const SETTINGS_PROVIDERS: &str = "icons/settings-providers.svg";
pub const SETTINGS_DEFAULTS: &str = "icons/settings-defaults.svg";
pub const SETTINGS_PLUGINS: &str = "icons/settings-plugins.svg";
pub const SETTINGS_REMOTE: &str = "icons/settings-remote.svg";
/// The session card's activity sections and a stopped task's mark.
pub const SUMMARY_BACKGROUND: &str = "icons/summary-background.svg";
pub const TASK_STOPPED: &str = "icons/task-stopped.svg";
/// The session card's pull request menu.
pub const PR_VIEW: &str = "icons/pr-view.svg";
pub const PR_REPAIR: &str = "icons/pr-repair.svg";
pub const PR_COMMENTS: &str = "icons/pr-comments.svg";
pub const PR_CHECKS: &str = "icons/pr-checks.svg";
pub const PR_CONFLICTS: &str = "icons/pr-conflicts.svg";
pub const PR_ADD_TO_CHAT: &str = "icons/pr-add-to-chat.svg";
pub const PR_GITHUB: &str = "icons/pr-github.svg";
/// A thought in the agent's activity.
pub const BRAIN: &str = "icons/brain.svg";

/// The cloud computer card's machine rows.
pub const CLOUD_CPU: &str = "icons/cloud-cpu.svg";
pub const CLOUD_MEMORY: &str = "icons/cloud-memory.svg";
pub const CLOUD_ACTIVITY: &str = "icons/cloud-activity.svg";

/// Serves both the compact control-icon set and the complete file-identity
/// icon theme through the single asset source registered at app startup.

// Automations (Hugeicons served by `zuse_icons`).
pub const AUTOMATION_WEBHOOK: &str = "icons/automation-webhook.svg";
pub const AUTOMATION_SECURITY: &str = "icons/automation-security.svg";
pub const AUTOMATION_MANUAL: &str = "icons/automation-manual.svg";
pub const AUTOMATION_MAIL: &str = "icons/automation-mail.svg";
pub const AUTOMATION_DESCRIBE: &str = "icons/automation-describe.svg";
pub const AUTOMATION_SUGGEST: &str = "icons/automation-suggest.svg";
pub const AUTOMATION_TEMPLATES: &str = "icons/automation-templates.svg";
pub const AUTOMATION_RUNS: &str = "icons/automation-runs.svg";
pub const AUTOMATION_EDIT: &str = "icons/automation-edit.svg";
pub const AUTOMATION_SIDEBAR: &str = "icons/automation-sidebar.svg";

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = zuse_icons::load_plugin_icon(path).or_else(|| zuse_icons::load(path)) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        if let Some(asset) = ControlAssets.load(path)? {
            return Ok(Some(asset));
        }
        crate::file_icons::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut assets = ControlAssets.list(path)?;
        assets.extend(crate::file_icons::Assets.list(path)?);
        assets.extend(
            zuse_icons::NAMES
                .iter()
                .filter(|name| name.starts_with(path))
                .map(|name| SharedString::from(*name)),
        );
        assets.sort();
        assets.dedup();
        Ok(assets)
    }
}

/// The Claude mark's brand orange (`#D97757`) — zuse keeps it even on the
/// monochrome surface.
pub fn claude_brand() -> Hsla {
    gpui::rgb(0xD97757).into()
}

/// An icon element for an embedded asset path. Size and colour are set by the
/// caller (`.size(..)`, `.text_color(..)`), matching the web app's
/// `[&_svg]:size-4` idiom.
/// GPUI's SVG painter reads the SVG's own text color; a color on its parent
/// does not provide the paint input. Always set `.text_color(..)` on the icon.
pub fn icon(path: &'static str) -> Svg {
    svg().path(path).flex_none()
}

fn codex_brand_image() -> &'static Arc<gpui::Image> {
    static IMAGE: OnceLock<Arc<gpui::Image>> = OnceLock::new();
    IMAGE.get_or_init(|| {
        Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Svg,
            include_bytes!("../assets/icons/codex-brand.svg").to_vec(),
        ))
    })
}

/// omp's mark is a gradient (`#ed4abf → #9b4dff → #5ad8e6`), and gpui's SVG
/// element paints every fill with the parent's text colour, so it renders as
/// an image like the Codex mark does.
fn omp_brand_image() -> &'static Arc<gpui::Image> {
    static IMAGE: OnceLock<Arc<gpui::Image>> = OnceLock::new();
    IMAGE.get_or_init(|| {
        Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Svg,
            include_bytes!("../assets/icons/omp-mark.svg").to_vec(),
        ))
    })
}

pub fn brand_icon(path: &'static str, size: f32, color: Hsla) -> gpui::AnyElement {
    use gpui::IntoElement as _;
    let image = match path {
        CODEX_MARK => Some(codex_brand_image()),
        OMP_MARK => Some(omp_brand_image()),
        _ => None,
    };
    if let Some(image) = image {
        gpui::img(image.clone())
            .size(px(size))
            .flex_none()
            .into_any_element()
    } else {
        icon(path)
            .size(px(size))
            .text_color(color)
            .into_any_element()
    }
}

#[cfg(test)]
mod brand_tests {
    use super::*;

    #[test]
    fn omp_brand_keeps_its_gradient() {
        let raster = omp_brand_image()
            .to_image_data(gpui::SvgRenderer::new(Arc::new(Assets)))
            .unwrap();
        let size = raster.size(0);
        let width: usize = i32::from(size.width) as usize;
        let height: usize = i32::from(size.height) as usize;
        let bytes = raster.as_bytes(0).unwrap();
        let pixel = |x: usize, y: usize| &bytes[(y * width + x) * 4..][..4];
        assert_eq!(pixel(0, 0)[3], 0);
        // gpui's raster is BGRA: red is `[2]`, blue is `[0]`.
        let top = pixel(width / 4, height / 4);
        let bottom = pixel(width * 9 / 16, height * 13 / 16);
        assert!(top[3] > 200 && bottom[3] > 200);
        assert!(top[2] > bottom[2], "top {top:?} bottom {bottom:?}");
        assert!(bottom[0] > top[0], "top {top:?} bottom {bottom:?}");
    }

    #[test]
    fn codex_brand_retains_transparency_and_gradient() {
        let raster = codex_brand_image()
            .to_image_data(gpui::SvgRenderer::new(Arc::new(Assets)))
            .unwrap();
        let size = raster.size(0);
        let width: usize = i32::from(size.width) as usize;
        let height: usize = i32::from(size.height) as usize;
        let bytes = raster.as_bytes(0).unwrap();
        let pixel = |x: usize, y: usize| &bytes[(y * width + x) * 4..][..4];
        assert_eq!(pixel(0, 0)[3], 0);
        let top = pixel(width / 2, height / 6);
        let bottom = pixel(width / 2, height * 5 / 6);
        assert!(top[3] > 200 && bottom[3] > 200);
        assert!(top[2] > bottom[2]);
    }
}

/// The Zuse Icons sidebar glyph (icons.zuse.sh "Sidebar" / "Right
/// sidebar"): a rounded frame holding a panel whose width morphs 5.5 → 1.75
/// as the sidebar closes. gpui SVGs are static, so it is drawn from quads in
/// the source's 24-unit space, scaled to `size`. `open` is the morph progress
/// (1 = open; drive it with [`crate::motion::state_t`]); `right` mirrors it.
pub fn sidebar_glyph(open: f32, right: bool, size: f32, color: Hsla) -> Div {
    let s = size / 24.0;
    // `<rect x=3 y=4 w=18 h=16 rx=4 stroke-width=1.75>`: the centered stroke
    // grows the box by half the stroke on each side.
    let stroke = 1.75;
    let frame = div()
        .absolute()
        .left(px((3.0 - stroke / 2.0) * s))
        .top(px((4.0 - stroke / 2.0) * s))
        .w(px((18.0 + stroke) * s))
        .h(px((16.0 + stroke) * s))
        .rounded(px((4.0 + stroke / 2.0) * s))
        .border(px(stroke * s))
        .border_color(color);
    // `<rect class=zi-panel x=6.5 y=7.5 w=5.5 h=9 rx=.875>`; closed: w=1.75.
    let inset = px(6.5 * s);
    let panel = div()
        .absolute()
        .top(px(7.5 * s))
        .w(px(crate::motion::lerp(1.75, 5.5, open.clamp(0.0, 1.0)) * s))
        .h(px(9.0 * s))
        .rounded(px(0.875 * s))
        .bg(color);
    let panel = if right {
        panel.right(inset)
    } else {
        panel.left(inset)
    };
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .child(frame)
        .child(panel)
}

/// The frame every panel toggle shares (`<rect x=3 y=4 w=18 h=16 rx=4
/// stroke-width=1.75>`), from quads so the strokes stay crisp at 16px.
fn panel_frame(s: f32, color: Hsla) -> Div {
    let stroke = 1.75;
    div()
        .absolute()
        .left(px((3.0 - stroke / 2.0) * s))
        .top(px((4.0 - stroke / 2.0) * s))
        .w(px((18.0 + stroke) * s))
        .h(px((16.0 + stroke) * s))
        .rounded(px((4.0 + stroke / 2.0) * s))
        .border(px(stroke * s))
        .border_color(color)
}

/// The session card toggle: [`sidebar_glyph`]'s frame with a panel in only
/// its top-right corner, drawn from the same quads so the strokes match the
/// sidebar toggles beside it.
pub fn corner_card_glyph(size: f32, color: Hsla) -> Div {
    let s = size / 24.0;
    let frame = panel_frame(s, color);
    // The open sidebar panel's footprint (x 12..17.5 from the right inset),
    // cut to its top half.
    let panel = div()
        .absolute()
        .top(px(7.5 * s))
        .right(px(6.5 * s))
        .w(px(5.5 * s))
        .h(px(4.5 * s))
        .rounded(px(0.875 * s))
        .bg(color);
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .child(frame)
        .child(panel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pull_request_icons_produce_visible_pixels() {
        let renderer = gpui::SvgRenderer::new(std::sync::Arc::new(Assets));
        for path in [
            PULL_REQUEST,
            DOCUMENT,
            FILE_CODE,
            FOLDER_WITH_FILES,
            CHECK,
            CHECKLIST,
            DANGER_TRIANGLE,
            CLOCK_CIRCLE,
            HISTORY,
            RESTORE,
            GLOBAL,
            COPY,
            REFRESH,
            ALT_ARROW_LEFT,
            ALT_ARROW_DOWN,
            ARROW_UP_RIGHT,
            EXPAND_ARROWS,
            COLLAPSE_ARROWS,
            CHAT_ROUND_LINE,
            GIT_BRANCH,
            CLOSE_CIRCLE,
            FOLDER_TREE,
        ] {
            let bytes = Assets.load(path).unwrap().unwrap();
            let image = renderer.render_single_frame(&bytes, 1.0).unwrap();
            assert!(
                image
                    .as_bytes(0)
                    .unwrap()
                    .chunks_exact(4)
                    .any(|pixel| pixel[3] != 0),
                "{path} rasterizes to an empty image"
            );
        }
    }

    #[test]
    fn every_registered_icon_loads_and_parses() {
        let assets = Assets;
        for path in assets.list("icons/").unwrap() {
            let bytes = assets
                .load(&path)
                .unwrap()
                .unwrap_or_else(|| panic!("missing asset {path}"));
            let text = std::str::from_utf8(&bytes).expect("icon svg is utf-8");
            assert!(text.contains("<svg"), "{path} is not an svg");
            assert!(text.contains("viewBox"), "{path} lacks a viewBox");
        }
    }
}
