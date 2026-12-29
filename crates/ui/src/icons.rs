//! Embedded control icons and provider brand assets.
//! Controls are Zuse's own solid set (`scripts/icons`), served by the shared
//! icon crate; file-identity glyphs keep their own theme.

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
    // Discord's, likewise.
    (DISCORD_MARK, "discord-mark"),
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
    (REPLY, "message-reply"),
    (REACT, "message-react"),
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
    (FLAG, "flag"),
    (QR, "qr"),
    (TAG, "tag"),
    (KEY_MINIMALISTIC, "key-minimalistic"),
    (KEYBOARD, "keyboard"),
    (HELP_CIRCLE, "help-circle"),
    (COFFEE, "coffee"),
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
    // Review toolbar set.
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
    (TOOL_INTERN, "tool-intern"),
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
    (MODEL_CODE_MARK, "model-code-mark"),
    (CURSOR_MARK, "cursor-mark"),
    (DEVIN_MARK, "devin-mark"),
    (GROK_MARK, "grok-mark"),
    (GEMINI_MARK, "gemini-mark"),
    // Model makers' marks for the picker, from @lobehub/icons-static-svg (MIT).
    (DEEPSEEK_MARK, "deepseek-mark"),
    (KIMI_MARK, "kimi-mark"),
    (GLM_MARK, "glm-mark"),
    (QWEN_MARK, "qwen-mark"),
    (MINIMAX_MARK, "minimax-mark"),
    (KIRO_MARK, "kiro-mark"),
    (HERMES_MARK, "hermes-mark"),
    (PI_MARK, "pi-mark"),
    (OMP_MARK, "omp-mark"),
    (MUSE_MARK, "muse-mark"),
    (OPENCODE_MARK, "opencode-mark"),
    (ANTIGRAVITY_MARK, "antigravity-mark"),
    // Site marks for compact links (`site_links`), drawn in one tint.
    (SITE_GITHUB, "site-github"),
    (SITE_X, "site-x"),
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
pub const ACCESS_ASK: &str = "icons/access-ask.svg";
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

// Automations (served by `zuse_icons`).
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

// GPUI's SVG renderer requests these paths and resolves the fallback faces by family.
const SVG_FONTS: &[(&str, &[u8])] = &[
    (
        "fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf",
        include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf"),
    ),
    (
        "fonts/lilex/Lilex-Regular.ttf",
        include_bytes!("../assets/fonts/Lilex-Regular.ttf"),
    ),
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(&(_, bytes)) = SVG_FONTS.iter().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        if let Some(bytes) = zuse_icons::load_plugin_icon(path).or_else(|| zuse_icons::load(path)) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        if let Some(asset) = ControlAssets.load(path)? {
            return Ok(Some(asset));
        }
        if let Some(asset) = crate::file_icons::Assets.load(path)? {
            return Ok(Some(asset));
        }
        // Icons only the shared panels use are listed there alone.
        zuse_viewport::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut assets = ControlAssets.list(path)?;
        for &(name, _) in SVG_FONTS {
            if name.starts_with(path) {
                assets.push(name.into());
            }
        }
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

/// Render the same color artwork in the picker and on the message, even
/// when the platform's default font supplies a monochrome emoji glyph.
pub(crate) fn reaction(emoji: &str, size: f32) -> gpui::AnyElement {
    use gpui::{IntoElement as _, StyledImage as _};
    macro_rules! bitmap {
        ($name:literal) => {{
            static IMAGE: OnceLock<Arc<gpui::Image>> = OnceLock::new();
            IMAGE.get_or_init(|| {
                Arc::new(gpui::Image::from_bytes(
                    gpui::ImageFormat::Png,
                    include_bytes!(concat!("../assets/reactions/", $name, ".png")).to_vec(),
                ))
            })
        }};
    }
    let image = match emoji {
        "👍" => bitmap!("like"),
        "👎" => bitmap!("dislike"),
        "❤️" | "❤" => bitmap!("love"),
        "😂" => bitmap!("laugh"),
        "🎉" => bitmap!("celebrate"),
        "👀" => bitmap!("eyes"), // Reactions saved by earlier desktop builds.
        _ => {
            return div()
                .text_size(px(size))
                .child(emoji.to_owned())
                .into_any_element();
        }
    };
    gpui::img(image.clone())
        .size(px(size))
        .object_fit(gpui::ObjectFit::Contain)
        .flex_none()
        .into_any_element()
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

/// Antigravity's arch in Google's colours, drawn as an image for the same
/// reason as the Codex mark: an SVG element paints in one text colour.
fn antigravity_brand_image() -> &'static Arc<gpui::Image> {
    static IMAGE: OnceLock<Arc<gpui::Image>> = OnceLock::new();
    IMAGE.get_or_init(|| {
        Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Svg,
            include_bytes!("../assets/icons/antigravity-brand.svg").to_vec(),
        ))
    })
}

/// A brand mark in one flat `color`, for quiet places (group headings) where
/// the full-colour marks [`brand_icon`] paints would shout.
pub fn mono_brand_icon(path: &'static str, size: f32, color: Hsla) -> gpui::AnyElement {
    use gpui::IntoElement as _;
    let path = if path == CODEX_MARK {
        MODEL_CODE_MARK
    } else {
        path
    };
    icon(path)
        .size(px(size))
        .flex_none()
        .text_color(color)
        .into_any_element()
}

pub fn brand_icon(path: &'static str, size: f32, color: Hsla) -> gpui::AnyElement {
    use gpui::IntoElement as _;
    let image = match path {
        CODEX_MARK => Some(codex_brand_image()),
        OMP_MARK => Some(omp_brand_image()),
        ANTIGRAVITY_MARK => Some(antigravity_brand_image()),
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

/// The sidebar toggle: two solid plates, split
/// by a gap, in the source's 24-unit space scaled to `size`. gpui SVGs are
/// static, so it is drawn from quads; the panel's width morphs 3.5 → 7.5 as
/// the sidebar opens. `open` is the morph progress (1 = open; drive it with
/// [`crate::motion::state_t`]); `right` mirrors it.
pub fn sidebar_glyph(open: f32, right: bool, size: f32, color: Hsla) -> Div {
    let s = size / 24.0;
    let panel_w = crate::motion::lerp(3.5, 7.5, open.clamp(0.0, 1.0));
    let content_w = PLATE_W - panel_w - PLATE_GAP;
    let panel = plate(panel_w, right, s).bg(color);
    let content = plate(content_w, !right, s).bg(color);
    let (panel, content) = if right {
        (panel.right(px(PLATE_X * s)), content.left(px(PLATE_X * s)))
    } else {
        (panel.left(px(PLATE_X * s)), content.right(px(PLATE_X * s)))
    };
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .child(content)
        .child(panel)
}

/// The toggles' plate: x 2..22, y 4..20 of the 24-unit grid.
const PLATE_X: f32 = 2.0;
const PLATE_Y: f32 = 4.0;
const PLATE_W: f32 = 20.0;
const PLATE_H: f32 = 16.0;
const PLATE_RADIUS: f32 = 3.5;
const PLATE_GAP: f32 = 1.6;
/// One part of a toggle's plate, `w` units wide. Its outer pair of corners
/// (the right pair when `outer_right`) take the plate's radius; the inner
/// pair stays nearly square where the parts meet across the gap.
fn plate(w: f32, outer_right: bool, s: f32) -> Div {
    let outer = px(PLATE_RADIUS * s);
    let inner = px(0.8 * s);
    let el = div()
        .absolute()
        .top(px(PLATE_Y * s))
        .w(px(w * s))
        .h(px(PLATE_H * s));
    if !outer_right {
        el.rounded_tl(outer)
            .rounded_bl(outer)
            .rounded_tr(inner)
            .rounded_br(inner)
    } else {
        el.rounded_tl(inner)
            .rounded_bl(inner)
            .rounded_tr(outer)
            .rounded_br(outer)
    }
}

/// The session card toggle: [`sidebar_glyph`]'s dimmed plate with a solid
/// card in its top-right corner.
pub fn corner_card_glyph(size: f32, color: Hsla) -> Div {
    let s = size / 24.0;
    let base = div()
        .absolute()
        .left(px(PLATE_X * s))
        .top(px(PLATE_Y * s))
        .w(px(PLATE_W * s))
        .h(px(PLATE_H * s))
        .rounded(px(PLATE_RADIUS * s))
        .bg(color.opacity(0.55));
    let card = div()
        .absolute()
        .top(px(PLATE_Y * s))
        .right(px(PLATE_X * s))
        .w(px(9.5 * s))
        .h(px(8.0 * s))
        .rounded_tr(px(PLATE_RADIUS * s))
        .rounded_bl(px(2.0 * s))
        .rounded_tl(px(0.8 * s))
        .rounded_br(px(0.8 * s))
        .bg(color);
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .child(base)
        .child(card)
}

#[cfg(test)]
#[test]
fn every_cloud_provider_has_a_mark() {
    for provider in zuse_protocol::cloud_computers::ProviderId::ALL {
        let path = format!("icons/cloud-{}.svg", provider.as_str());
        assert!(Assets.load(&path).unwrap().is_some(), "{path}");
    }
}
