//! In-app "What's new": a sidebar card for the running release until it is
//! dismissed, and a dialog that pages through the changelog bundled into the
//! binary ([`zuse_update::changelog`]).
//!
//! Releases with hand-written notes (`assets/whats-new.json`) open on a stage:
//! the headline feature drawn with the app's own surfaces, text and controls,
//! rising from the bottom edge of a grain field in the release's tint. The summary is the headline, followed by the highlights. Releases
//! without notes skip the stage and list their changelog bullets instead.
//!
//! Every release adds its notes when the version is bumped; a test fails
//! until the workspace version has an entry with a known scene (see
//! "Preparing a release" in `internal-docs/packaging.md`).

use super::*;
use crate::theme::mix;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::OnceLock;
use zuse_update::changelog::{self, ChangeKind, Release};

/// Website changelog with every release.
const ALL_RELEASES_URL: &str = "https://www.zuse.sh/changelog";
/// Changelog bullets listed for releases without hand-written notes.
const MAX_FALLBACK_HIGHLIGHTS: usize = 4;
/// Widest the dialog gets; narrower windows shrink it to fit.
const DIALOG_WIDTH: f32 = 480.0;
/// Width the stage scenes were designed for.
const STAGE_DESIGN_WIDTH: f32 = 520.0;
/// Dialog width below which the footer drops its "All releases" link.
const ROOMY_FOOTER_WIDTH: f32 = 460.0;
/// Space kept between the dialog and the window edges.
const DIALOG_MARGIN: f32 = 16.0;
/// Stage height at full scale.
const STAGE_HEIGHT: f32 = 228.0;
/// Smallest scale the stage's scene shrinks to in a narrow dialog.
const MIN_STAGE_SCALE: f32 = 0.62;
/// Inset shared by the dialog's copy and its footer band.
const INSET: f32 = 20.0;
const CARD_THUMB_HEIGHT: f32 = 96.0;
/// The compact sidebar card draws every scene at this fraction of full size.
const COMPACT_SCALE: f32 = 0.56;

// ---------------------------------------------------------------------------
// Data
// ---------------------------------------------------------------------------

/// Bundled releases, newest first.
pub(super) fn releases() -> &'static [Release] {
    static RELEASES: OnceLock<Vec<Release>> = OnceLock::new();
    RELEASES.get_or_init(changelog::bundled)
}

/// The bundled release matching the running version, if the changelog has it.
fn current_index() -> Option<usize> {
    let version = zuse_update::current_version();
    releases().iter().position(|r| r.version == version)
}

/// Hand-written notes for one release.
#[derive(Debug, Deserialize)]
pub(super) struct Notes {
    pub summary: String,
    #[serde(default)]
    pub scene: Option<String>,
    #[serde(default)]
    pub tint: Option<String>,
    pub highlights: Vec<NoteHighlight>,
}

#[derive(Debug, Deserialize)]
pub(super) struct NoteHighlight {
    pub icon: String,
    pub title: String,
    pub body: String,
}

const NOTES_JSON: &str = include_str!("../../assets/whats-new.json");

pub(super) fn all_notes() -> &'static HashMap<String, Notes> {
    static NOTES: OnceLock<HashMap<String, Notes>> = OnceLock::new();
    NOTES.get_or_init(|| match serde_json::from_str(NOTES_JSON) {
        Ok(notes) => notes,
        Err(error) => {
            tracing::warn!(%error, "invalid whats-new.json; using changelog bullets");
            HashMap::new()
        }
    })
}

fn notes(release: &Release) -> Option<&'static Notes> {
    all_notes().get(&release.version)
}

/// Icon names usable in `whats-new.json`.
pub(super) fn named_icon(name: &str) -> Option<&'static str> {
    Some(match name {
        "refresh" => icons::REFRESH,
        "checklist" => icons::CHECKLIST,
        "terminal" => icons::TERMINAL,
        "star" => icons::STAR,
        "globe" => icons::GLOBE,
        "pull-request" => icons::PULL_REQUEST,
        "settings" => icons::SETTINGS_MINIMALISTIC,
        "chat" => icons::CHAT_ROUND_LINE,
        "agent" | "bot" => icons::AGENT,
        "monitor" => icons::MONITOR,
        "keyboard" => icons::KEYBOARD,
        "branch" => icons::GIT_BRANCH,
        "cloud" => icons::CLOUD,
        "bell" => icons::BELL,
        "bolt" => icons::FAST_TIER,
        "wrench" => icons::PR_REPAIR,
        "sparkle" => icons::MAGIC_STICK_3,
        "laptop" => icons::LAPTOP,
        "folder" => icons::FOLDER_WITH_FILES,
        "activity" => icons::CLOUD_ACTIVITY,
        "history" => icons::HISTORY,
        "microphone" => icons::MICROPHONE,
        _ => return None,
    })
}

fn kind_icon(kind: ChangeKind) -> &'static str {
    match kind {
        ChangeKind::Added => icons::MAGIC_STICK_3,
        ChangeKind::Changed => icons::REFRESH,
        ChangeKind::Fixed => icons::PR_REPAIR,
        ChangeKind::Other => icons::STAR,
    }
}

/// `2026-11-15` in the interface language, or the raw string if it doesn't parse.
fn release_date(date: &str, cx: &App) -> String {
    let mut parts = date.split('-');
    let parsed = (|| {
        let year = parts.next()?.parse().ok()?;
        let month = parts.next()?.parse().ok()?;
        let day = parts.next()?.parse().ok()?;
        crate::localization::localizer(cx).date(year, month, day)
    })();
    parsed.unwrap_or_else(|| date.to_owned())
}

/// One row of the dialog's highlight list.
struct Row {
    icon: &'static str,
    title: String,
    body: Option<String>,
    /// Hand-written highlights carry a short title worth setting in medium
    /// weight; changelog bullets are full sentences and read as prose.
    headline: bool,
}

/// Hand-written highlights when the release has them, else changelog bullets.
fn rows(release: &Release) -> Vec<Row> {
    match notes(release) {
        Some(notes) => notes
            .highlights
            .iter()
            .map(|h| Row {
                icon: named_icon(&h.icon).unwrap_or(icons::STAR),
                title: h.title.clone(),
                body: Some(h.body.clone()),
                headline: true,
            })
            .collect(),
        None => release
            .highlights()
            .into_iter()
            .take(MAX_FALLBACK_HIGHLIGHTS)
            .map(|h| Row {
                icon: kind_icon(h.kind),
                title: h.title,
                body: h.detail,
                headline: false,
            })
            .collect(),
    }
}

/// Fit the dialog to the window and scale its original scene design to match.
fn dialog_layout(viewport_width: f32) -> (f32, f32) {
    let width = DIALOG_WIDTH
        .min(viewport_width - DIALOG_MARGIN * 2.0)
        .max(0.0);
    let scale = (width / STAGE_DESIGN_WIDTH).clamp(MIN_STAGE_SCALE, 1.0);
    (width, scale)
}

// ---------------------------------------------------------------------------
// Stage tint
// ---------------------------------------------------------------------------

/// Hue of the stage's grain. Olive is the send key's own colour.
struct Tint {
    name: &'static str,
    rgb: [u8; 3],
}

const TINTS: [Tint; 4] = [
    Tint {
        name: "olive",
        rgb: [230, 244, 81],
    },
    Tint {
        name: "teal",
        rgb: [86, 170, 160],
    },
    Tint {
        name: "slate",
        rgb: [128, 142, 196],
    },
    Tint {
        name: "sand",
        rgb: [200, 162, 108],
    },
];

/// The release's tint: named in its notes, else stable per version.
pub(super) fn tint_index(release: &Release) -> usize {
    if let Some(index) = notes(release)
        .and_then(|n| n.tint.as_deref())
        .and_then(|name| TINTS.iter().position(|t| t.name == name))
    {
        return index;
    }
    let hash = release
        .version
        .bytes()
        .fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    hash as usize % TINTS.len()
}

/// The wash colour: olive follows the primary key (so an accent theme's keys
/// and stage agree), the other tints are fixed hues.
fn tint_ink(release: &Release, theme: &Theme) -> gpui::Hsla {
    let tint = &TINTS[tint_index(release)];
    if tint.name == "olive" {
        return popover::action_fill(theme);
    }
    let [r, g, b] = tint.rgb;
    gpui::Rgba {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: 1.0,
    }
    .into()
}

// ---------------------------------------------------------------------------
// Scenes: the headline feature, drawn with the app's own surfaces
// ---------------------------------------------------------------------------

/// Sizes scaled for the dialog (`k = 1`), a narrow dialog, or the sidebar card.
#[derive(Clone, Copy)]
struct Scale(f32);

impl Scale {
    fn px(self, value: f32) -> Pixels {
        px(value * self.0)
    }
}

/// An app surface in the scene: an opaque panel, framed like a window.
fn scene_panel(theme: &Theme, k: Scale, width: f32, radius: f32) -> gpui::Div {
    div()
        .w(k.px(width))
        .flex()
        .flex_col()
        .rounded(k.px(radius))
        .border_1()
        .border_color(theme.border_strong)
        .bg(theme.surface_dialog)
        .shadow_md()
        .text_color(theme.text)
        .text_size(k.px(13.0))
}

/// A floating menu in the scene. Overlaps text, so it paints in its own
/// layer (see `frost::layered`).
fn scene_menu(theme: &Theme, k: Scale, width: f32) -> gpui::Div {
    scene_panel(theme, k, width, 9.0)
        .p(k.px(4.0))
        .shadow_lg()
        .text_size(k.px(12.0))
}

/// A menu row; the selected one carries the accent fill and a check.
fn scene_option(theme: &Theme, k: Scale, selected: bool) -> gpui::Div {
    div()
        .px(k.px(8.0))
        .py(k.px(5.0))
        .rounded(k.px(6.0))
        .flex()
        .items_center()
        .gap(k.px(8.0))
        .when(selected, |s| {
            s.bg(theme.accent_fill()).text_color(theme.text_strong)
        })
}

fn scene_check(theme: &Theme, k: Scale) -> gpui::Svg {
    icon(icons::CHECK)
        .size(k.px(12.0))
        .text_color(theme.text_strong)
}

/// A crop of the Settings window: the App sidebar on General, and the About
/// Zuse card with the update channel menu open on Preview. Page labels are
/// the settings page's own strings; the sidebar mirrors its section list.
fn update_channel_scene(theme: &Theme, k: Scale, cx: &App) -> AnyElement {
    let general = tr(cx, msg::settings::settings_page_general);
    let nav_item = |glyph: &'static str, label: SharedString, selected: bool| {
        div()
            .px(k.px(8.0))
            .py(k.px(5.0))
            .flex()
            .items_center()
            .gap(k.px(8.0))
            .rounded(k.px(6.0))
            .when(selected, |s| {
                s.bg(theme.accent_fill()).text_color(theme.text_strong)
            })
            .child(
                icon(glyph)
                    .flex_none()
                    .size(k.px(13.0))
                    .text_color(if selected {
                        theme.text_strong
                    } else {
                        theme.text_muted
                    }),
            )
            .child(div().min_w_0().truncate().child(label))
    };
    let nav = div()
        .flex_none()
        .w(k.px(156.0))
        .px(k.px(7.0))
        .py(k.px(10.0))
        .flex()
        .flex_col()
        .bg(mix(theme.surface_dialog, theme.surface, 0.5))
        .border_r_1()
        .border_color(theme.border)
        .child(
            div()
                .px(k.px(8.0))
                .pt(k.px(4.0))
                .pb(k.px(5.0))
                .text_size(k.px(11.0))
                .text_color(theme.text_muted)
                .child("App"),
        )
        .child(nav_item(icons::SETTINGS, general.clone().into(), true))
        .children(
            [
                (icons::PEN, "Appearance"),
                (icons::BELL, "Notifications"),
                (icons::MICROPHONE, "Voice"),
                (icons::KEYBOARD, "Keyboard shortcuts"),
                (icons::FOLDER, "Files"),
                (icons::MONITOR, "Remote access"),
            ]
            .into_iter()
            .map(|(glyph, label)| nav_item(glyph, label.into(), false)),
        );

    let preview = tr(cx, msg::settings::update_channel_preview);
    let select = div()
        .flex_none()
        .w(k.px(96.0))
        .px(k.px(9.0))
        .py(k.px(5.0))
        .flex()
        .items_center()
        .justify_between()
        .rounded(k.px(7.0))
        .border_1()
        .border_color(theme.border_strong)
        .bg(theme.surface_dialog)
        .text_color(theme.text_strong)
        .child(preview.clone())
        .child(
            icon(icons::ALT_ARROW_DOWN)
                .size(k.px(11.0))
                .text_color(theme.text_muted),
        );
    let menu = div()
        .absolute()
        .top(k.px(46.0))
        .right(k.px(11.0))
        .child(crate::frost::layered(
            scene_menu(theme, k, 96.0)
                .child(
                    scene_option(theme, k, false)
                        .child(tr(cx, msg::settings::update_channel_stable)),
                )
                .child(
                    scene_option(theme, k, true)
                        .justify_between()
                        .child(preview)
                        .child(scene_check(theme, k)),
                ),
        ));
    let channel_row = div()
        .relative()
        .px(k.px(11.0))
        .py(k.px(9.0))
        .flex()
        .items_start()
        .gap(k.px(10.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(k.px(2.0))
                .child(
                    div()
                        .truncate()
                        .child(tr(cx, msg::settings::update_channel_label)),
                )
                .child(
                    div()
                        .line_clamp(2)
                        .text_size(k.px(11.0))
                        .line_height(k.px(15.0))
                        .text_color(theme.text_muted)
                        .child(tr(cx, msg::native::release_channel_description)),
                ),
        )
        .child(select)
        .child(menu);
    let page = div()
        .flex_1()
        .min_w_0()
        .px(k.px(14.0))
        .pt(k.px(14.0))
        .flex()
        .flex_col()
        .child(
            div()
                .text_size(k.px(14.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_strong)
                .child(general),
        )
        .child(
            div()
                .px(k.px(2.0))
                .pt(k.px(12.0))
                .pb(k.px(5.0))
                .text_size(k.px(11.0))
                .text_color(theme.text_muted)
                .child(tr(cx, msg::native::about_zuse)),
        )
        .child(
            div()
                .rounded(k.px(10.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.ink(0.03))
                .child(channel_row),
        );

    scene_panel(theme, k, 468.0, 12.0)
        // Taller than the stage: the window runs on past the bottom edge.
        .min_h(k.px(300.0))
        .flex_row()
        .overflow_hidden()
        .text_size(k.px(12.0))
        .child(nav)
        .child(page)
        .into_any_element()
}

/// The composer with the model picker open on its Favorites, the send key
/// in the primary accent.
fn model_picker_scene(theme: &Theme, k: Scale) -> AnyElement {
    let star = || {
        icon(icons::STAR_BOLD)
            .size(k.px(12.0))
            .text_color(gpui::rgb(0xd9a326))
    };
    let model = |name: &'static str, detail: &'static str, selected: bool| {
        scene_option(theme, k, selected)
            .gap(k.px(9.0))
            .py(k.px(6.0))
            .child(star())
            .child(div().flex_1().child(name))
            .child(if selected {
                scene_check(theme, k).into_any_element()
            } else {
                div()
                    .text_size(k.px(11.0))
                    .text_color(theme.text_muted)
                    .child(detail)
                    .into_any_element()
            })
    };
    let picker = scene_menu(theme, k, 238.0)
        .p(k.px(5.0))
        .text_size(k.px(13.0))
        .child(
            div()
                .px(k.px(8.0))
                .pt(k.px(6.0))
                .pb(k.px(4.0))
                .text_size(k.px(11.0))
                .text_color(theme.text_muted)
                .child("Favorites"),
        )
        .child(model("Sonnet 4.6", "", true))
        .child(model("Opus 4.6", "Deep work", false))
        .child(model("GPT-5.4", "Fast", false))
        .child(
            div()
                .mx(k.px(4.0))
                .my(k.px(4.0))
                .h(px(1.0))
                .bg(theme.border),
        )
        .child(
            scene_option(theme, k, false)
                .py(k.px(6.0))
                .justify_between()
                .text_color(theme.text_muted)
                .child("All models")
                .child(
                    icon(icons::ALT_ARROW_RIGHT)
                        .size(k.px(11.0))
                        .text_color(theme.text_muted),
                ),
        );
    let chip = |glyph: gpui::Svg, label: &'static str, active: bool| {
        div()
            .flex()
            .items_center()
            .gap(k.px(6.0))
            .px(k.px(8.0))
            .py(k.px(4.0))
            .rounded(k.px(7.0))
            .text_size(k.px(12.0))
            .when(active, |s| {
                s.bg(theme.accent_fill()).text_color(theme.text_strong)
            })
            .child(glyph)
            .child(label)
            .child(
                icon(icons::ALT_ARROW_DOWN)
                    .size(k.px(10.0))
                    .text_color(theme.text_muted),
            )
    };
    let send = popover::solid_key(
        div()
            .ml_auto()
            .size(k.px(30.0))
            .rounded(k.px(8.0))
            .flex()
            .items_center()
            .justify_center(),
        theme,
        popover::ActionTone::Primary,
        8.0 * k.0,
    )
    .child(
        icon(icons::ARROW_UP)
            .relative()
            .size(k.px(14.0))
            .text_color(popover::action_text(theme)),
    );
    let composer = scene_panel(theme, k, 436.0, 14.0)
        .px(k.px(12.0))
        .pt(k.px(12.0))
        .pb(k.px(24.0))
        .child(
            div()
                .px(k.px(4.0))
                .pt(k.px(2.0))
                .pb(k.px(14.0))
                .text_color(theme.text_faint)
                .child("Ask for a change, or @ a file"),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(k.px(6.0))
                .child(chip(star(), "Sonnet 4.6", true))
                .child(chip(
                    icon(icons::DASHBOARD_SPEED)
                        .size(k.px(12.0))
                        .text_color(theme.text_muted),
                    "Medium",
                    false,
                ))
                .child(send),
        );
    div()
        .relative()
        .w(k.px(436.0))
        .h_full()
        .child(
            div()
                .absolute()
                .left_0()
                .bottom(k.px(-14.0))
                .child(composer),
        )
        .child(
            div()
                .absolute()
                .left(k.px(12.0))
                .top(k.px(18.0))
                .child(crate::frost::layered(picker)),
        )
        .into_any_element()
}

/// Height of the computer approval card in scene units, and the space kept
/// above and below it on a short stage.
const APPROVAL_CARD_HEIGHT: f32 = 192.0;
const APPROVAL_MARGIN: f32 = 10.0;

/// The approval scene's scale on a stage `height` tall: the stage's own
/// scale, shrunk further when needed so the whole card, actions included,
/// stays on a short stage such as the sidebar card's.
fn approval_scale(k: Scale, height: f32) -> Scale {
    fit_scale(k, height, APPROVAL_CARD_HEIGHT)
}

/// The stage's own scale, shrunk further when needed so a card
/// `card_height` tall keeps its margins on a stage `height` tall.
fn fit_scale(k: Scale, height: f32, card_height: f32) -> Scale {
    Scale(k.0.min(height / (card_height + APPROVAL_MARGIN * 2.0)))
}

/// A cloud chat asking to run a command on your own computer: the approval
/// that takes the composer's place, laid out like the real prompt
/// (`composer::computers`), under the message that asked for it.
fn computer_approval_scene(theme: &Theme, k: Scale) -> AnyElement {
    let ghost = |label: &'static str| {
        div()
            .flex_none()
            .h(k.px(28.0))
            .px(k.px(8.0))
            .flex()
            .items_center()
            .rounded(k.px(6.0))
            .text_size(k.px(11.0))
            .text_color(theme.text_muted)
            .child(label)
    };
    let allow_once = popover::solid_key(
        div()
            .flex_none()
            .ml(k.px(4.0))
            .h(k.px(28.0))
            .px(k.px(12.0))
            .flex()
            .items_center()
            .rounded(k.px(8.0))
            .text_size(k.px(11.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(popover::action_text(theme)),
        theme,
        popover::ActionTone::Primary,
        8.0 * k.0,
    )
    .child(div().relative().child("Allow once"));
    let header = div()
        .h(k.px(24.0))
        .flex()
        .items_center()
        .gap(k.px(8.0))
        .child(
            div()
                .flex_none()
                .size(k.px(24.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(k.px(6.0))
                .bg(theme.muted_fill())
                .child(
                    icon(icons::LAPTOP)
                        .size(k.px(14.0))
                        .text_color(theme.text_muted),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(k.px(12.0))
                .text_color(theme.text_muted)
                .child("Computer"),
        );
    let command = div()
        .mt(k.px(10.0))
        .rounded(k.px(6.0))
        .px(k.px(10.0))
        .py(k.px(7.0))
        .bg(theme.muted_fill().opacity(0.45))
        .font_family(theme.font_mono.clone())
        .text_size(k.px(11.0))
        .line_height(k.px(16.0))
        .text_color(theme.text)
        .child(div().text_color(theme.text_muted).child("~/code/zuse"))
        .child("$ cargo test");
    let actions = div()
        .mt(k.px(10.0))
        .flex()
        .items_center()
        .gap(k.px(4.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(k.px(10.0))
                .text_color(theme.text_muted)
                .child("zsh"),
        )
        .child(ghost("Deny"))
        .child(ghost("Allow for this chat"))
        .child(ghost("Allow always"))
        .child(allow_once);
    let card = scene_panel(theme, k, 436.0, 12.0)
        .flex_none()
        .h(k.px(APPROVAL_CARD_HEIGHT))
        .p(k.px(12.0))
        .overflow_hidden()
        .child(header)
        .child(
            div()
                .mt(k.px(10.0))
                .text_size(k.px(13.0))
                .line_height(k.px(20.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_strong)
                .child("Run this command on your computer?"),
        )
        .child(
            div()
                .truncate()
                .text_size(k.px(12.0))
                .line_height(k.px(18.0))
                .text_color(theme.text_muted)
                .child("Swaraj's MacBook"),
        )
        .child(command)
        .child(actions);
    // The message that asked for it; a short stage crops it off the top.
    let request = div()
        .flex_none()
        .self_end()
        .px(k.px(12.0))
        .py(k.px(5.0))
        .rounded(k.px(12.0))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_dialog)
        .shadow_sm()
        .text_size(k.px(12.0))
        .line_height(k.px(18.0))
        .text_color(theme.text)
        .child("Run the tests on my Mac");
    div()
        .w(k.px(436.0))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .gap(k.px(8.0))
        .child(request)
        .child(card)
        .into_any_element()
}

/// Height of the machine image proposal card in scene units.
const SETUP_CARD_HEIGHT: f32 = 196.0;

/// A setup chat's proposal for the machine image, laid out like the real
/// `MachineImageProposal` card (`ui_block::machine_image`): the setup script
/// as a diff, the repository it adds, and Discard / Apply & rebuild, under
/// the message that asked for it.
fn machine_setup_scene(theme: &Theme, k: Scale) -> AnyElement {
    let label = |text: &'static str| {
        div()
            .flex_none()
            .text_size(k.px(10.0))
            .line_height(k.px(14.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text_muted)
            .child(text)
    };
    let script_line = |mark: &'static str, text: &'static str, added: bool| {
        div()
            .flex()
            .gap(k.px(8.0))
            .px(k.px(4.0))
            .rounded(k.px(3.0))
            .when(added, |d| d.bg(theme.diff_add.opacity(0.14)))
            .text_color(if added { theme.text } else { theme.text_muted })
            .child(
                div()
                    .flex_none()
                    .w(k.px(8.0))
                    .when(added, |d| d.text_color(theme.diff_add))
                    .child(mark),
            )
            .child(div().flex_1().min_w_0().truncate().child(text))
    };
    let script = div()
        .mt(k.px(4.0))
        .flex()
        .flex_col()
        .p(k.px(6.0))
        .rounded(k.px(8.0))
        .bg(theme.muted_fill().opacity(0.45))
        .font_family(theme.font_mono.clone())
        .text_size(k.px(10.5))
        .line_height(k.px(15.0))
        .child(script_line(
            " ",
            "apt-get install -y build-essential",
            false,
        ))
        .child(script_line(
            "+",
            "curl -sSf https://sh.rustup.rs | sh -s -- -y",
            true,
        ))
        .child(script_line(
            "+",
            "rustup component add clippy rustfmt",
            true,
        ));
    let repositories = div()
        .mt(k.px(8.0))
        .h(k.px(18.0))
        .flex()
        .items_center()
        .gap(k.px(10.0))
        .child(label("Repositories"))
        .child(
            div()
                .flex()
                .items_center()
                .gap(k.px(6.0))
                .text_size(k.px(12.0))
                .child(div().text_color(theme.diff_add).child("+"))
                .child(div().text_color(theme.text).child("acme/api")),
        );
    let apply = popover::solid_key(
        div()
            .flex_none()
            .h(k.px(28.0))
            .px(k.px(12.0))
            .flex()
            .items_center()
            .rounded(k.px(8.0))
            .text_size(k.px(11.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(popover::action_text(theme)),
        theme,
        popover::ActionTone::Primary,
        8.0 * k.0,
    )
    .child(div().relative().child("Apply & rebuild"));
    let actions = div()
        .mt(k.px(10.0))
        .flex()
        .items_center()
        .justify_end()
        .gap(k.px(6.0))
        .child(
            div()
                .flex_none()
                .h(k.px(28.0))
                .px(k.px(10.0))
                .flex()
                .items_center()
                .text_size(k.px(11.0))
                .text_color(theme.text_muted)
                .child("Discard"),
        )
        .child(apply);
    let header = div()
        .h(k.px(20.0))
        .flex()
        .items_center()
        .gap(k.px(8.0))
        .child(
            icon(icons::MONITOR)
                .flex_none()
                .size(k.px(15.0))
                .text_color(theme.text),
        )
        .child(
            div()
                .flex_none()
                .text_size(k.px(13.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_strong)
                .child("Proposed change"),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(k.px(11.0))
                .text_color(theme.text_muted)
                .child("· Machine image"),
        );
    let card = scene_panel(theme, k, 436.0, 14.0)
        .flex_none()
        .h(k.px(SETUP_CARD_HEIGHT))
        .px(k.px(14.0))
        .py(k.px(12.0))
        .overflow_hidden()
        .child(header)
        .child(div().mt(k.px(8.0)).child(label("Setup script")))
        .child(script)
        .child(repositories)
        .child(actions);
    // The message that asked for it; a short stage crops it off the top.
    let request = div()
        .flex_none()
        .self_end()
        .px(k.px(12.0))
        .py(k.px(5.0))
        .rounded(k.px(12.0))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_dialog)
        .shadow_sm()
        .text_size(k.px(12.0))
        .line_height(k.px(18.0))
        .text_color(theme.text)
        .child("Install Rust and add acme/api to my image");
    div()
        .w(k.px(436.0))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .gap(k.px(8.0))
        .child(request)
        .child(card)
        .into_any_element()
}

/// Heights of the image build scene's build card and draft bar in scene
/// units, and of the whole scene (card, gap and bar).
const BUILD_CARD_HEIGHT: f32 = 178.0;
const BUILD_BAR_HEIGHT: f32 = 40.0;
const IMAGE_BUILD_HEIGHT: f32 = BUILD_CARD_HEIGHT + 8.0 + BUILD_BAR_HEIGHT;

/// A setup chat after Rebuild, laid out like the real panel above its
/// composer (`machine_setup_cards`): the live build card with its steps,
/// and the floating bar with the next draft.
fn image_build_scene(theme: &Theme, k: Scale) -> AnyElement {
    // The build card's mini spinner, held still: a 2×3 grid fading along
    // its snake.
    let spinner = |cell: f32| {
        let dot = |alpha: f32| {
            div()
                .size(k.px(cell))
                .rounded(k.px(cell / 2.0))
                .bg(theme.text.opacity(alpha))
        };
        let row = |a: f32, b: f32| {
            div()
                .flex()
                .gap(k.px(cell / 2.0))
                .child(dot(a))
                .child(dot(b))
        };
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(k.px(cell / 2.0))
            .child(row(1.0, 0.75))
            .child(row(0.3, 0.55))
            .child(row(0.18, 0.18))
    };
    enum Mark {
        Done,
        Current,
        Upcoming,
    }
    let step = |mark: Mark, label: &'static str, detail: &'static str, time: &'static str| {
        let (glyph, tone): (AnyElement, gpui::Hsla) = match mark {
            Mark::Done => (
                icon(icons::CHECK)
                    .size(k.px(11.0))
                    .text_color(theme.success)
                    .into_any_element(),
                theme.text_muted,
            ),
            Mark::Current => (spinner(1.5).into_any_element(), theme.text),
            Mark::Upcoming => (
                div()
                    .size(k.px(4.0))
                    .rounded_full()
                    .bg(theme.text_faint)
                    .into_any_element(),
                theme.text_faint,
            ),
        };
        div()
            .flex()
            .items_center()
            .gap(k.px(8.0))
            .h(k.px(15.0))
            .text_size(k.px(11.5))
            .child(
                div()
                    .w(k.px(12.0))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .child(glyph),
            )
            .child(div().flex_none().text_color(tone).child(label))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.text_faint)
                    .child(detail),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(k.px(10.5))
                    .text_color(theme.text_muted)
                    .child(time),
            )
    };
    let settings = || {
        icon(icons::SETTINGS_MINIMALISTIC)
            .flex_none()
            .size(k.px(13.0))
            .text_color(theme.text_muted)
    };
    let header = div()
        .h(k.px(20.0))
        .flex()
        .items_center()
        .gap(k.px(8.0))
        .child(spinner(2.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(k.px(12.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text)
                .child("Building your machine image"),
        )
        .child(
            div()
                .flex_none()
                .text_size(k.px(11.5))
                .text_color(theme.text_muted)
                .child("1m 48s"),
        )
        .child(settings());
    let steps = div()
        .flex()
        .flex_col()
        .gap(k.px(1.0))
        .pl(k.px(2.0))
        .child(step(Mark::Done, "Queued", "", "3s"))
        .child(step(Mark::Done, "Starting build machine", "", "21s"))
        .child(step(Mark::Done, "Running setup script", "", "1m 12s"))
        .child(step(Mark::Current, "Adding repositories", "acme/api", ""))
        .child(step(Mark::Upcoming, "Cleaning up", "", ""))
        .child(step(Mark::Upcoming, "Saving image", "", ""))
        .child(step(Mark::Upcoming, "Checking image", "", ""))
        .child(step(Mark::Upcoming, "Publishing image", "", ""));
    let card = scene_panel(theme, k, 436.0, 12.0)
        .flex_none()
        .h(k.px(BUILD_CARD_HEIGHT))
        .px(k.px(12.0))
        .py(k.px(10.0))
        .gap(k.px(8.0))
        .overflow_hidden()
        .child(header)
        .child(steps);
    let rebuild = popover::solid_key(
        div()
            .flex_none()
            .h(k.px(26.0))
            .px(k.px(12.0))
            .flex()
            .items_center()
            .rounded(k.px(7.0))
            .text_size(k.px(11.5))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(popover::action_text(theme)),
        theme,
        popover::ActionTone::Primary,
        7.0 * k.0,
    )
    .child(div().relative().child("Rebuild"));
    let bar = scene_panel(theme, k, 436.0, 12.0)
        .flex_none()
        .h(k.px(BUILD_BAR_HEIGHT))
        .flex_row()
        .items_center()
        .gap(k.px(8.0))
        .pl(k.px(14.0))
        .pr(k.px(7.0))
        .shadow_lg()
        .child(
            icon(icons::INFO_CIRCLE)
                .flex_none()
                .size(k.px(13.0))
                .text_color(theme.text_muted),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(k.px(6.0))
                .text_size(k.px(12.0))
                .child(
                    div()
                        .flex_none()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .child("Machine changes ready"),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.text_muted)
                        .child("Script changed"),
                ),
        )
        .child(settings())
        .child(
            div()
                .flex_none()
                .px(k.px(8.0))
                .text_size(k.px(11.5))
                .text_color(theme.text_muted)
                .child("Discard"),
        )
        .child(rebuild);
    div()
        .w(k.px(436.0))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .gap(k.px(8.0))
        .child(card)
        .child(bar)
        .into_any_element()
}

/// Width and height of the cloud desktop scene's window in scene units, and
/// the width of its chat column.
const DESKTOP_WINDOW_WIDTH: f32 = 456.0;
const DESKTOP_WINDOW_HEIGHT: f32 = 196.0;
const DESKTOP_CHAT_WIDTH: f32 = 168.0;

/// A cloud chat with the Desktop pane open on the right, laid out like the
/// real right pane (`desktop_panel`): the chat that asked on the left, and
/// the cloud computer's screen with a browser on the app and a terminal.
/// The screen is the remote machine's own, so its colours don't follow the
/// theme.
fn cloud_desktop_scene(theme: &Theme, k: Scale) -> AnyElement {
    let bubble = div()
        .flex_none()
        .self_end()
        .px(k.px(10.0))
        .py(k.px(4.0))
        .rounded(k.px(10.0))
        .bg(theme.muted_fill())
        .text_size(k.px(11.0))
        .line_height(k.px(16.0))
        .text_color(theme.text)
        .child("Check the sign-in page");
    let reply = div()
        .text_size(k.px(11.0))
        .line_height(k.px(16.0))
        .text_color(theme.text_muted)
        .child("Opened it in the browser on the desktop. The form loads and signs in.");
    let composer = div()
        .flex_none()
        .h(k.px(28.0))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .rounded(k.px(8.0))
        .border_1()
        .border_color(theme.border)
        .text_size(k.px(11.0))
        .text_color(theme.text_faint)
        .child("Do anything…");
    let chat = div()
        .flex_none()
        .w(k.px(DESKTOP_CHAT_WIDTH))
        .h_full()
        .p(k.px(10.0))
        .flex()
        .flex_col()
        .gap(k.px(8.0))
        .child(bubble)
        .child(reply)
        .child(div().flex_1())
        .child(composer);
    let tab = div()
        .flex_none()
        .h(k.px(20.0))
        .px(k.px(8.0))
        .flex()
        .items_center()
        .gap(k.px(5.0))
        .rounded(k.px(6.0))
        .bg(theme.muted_fill())
        .text_size(k.px(11.0))
        .text_color(theme.text)
        .child(
            icon(icons::MONITOR)
                .size(k.px(12.0))
                .text_color(theme.text_muted),
        )
        .child("Desktop");
    let tabs = div()
        .flex_none()
        .h(k.px(30.0))
        .px(k.px(6.0))
        .flex()
        .items_center()
        .gap(k.px(6.0))
        .border_b_1()
        .border_color(theme.border)
        .child(tab)
        .child(
            icon(icons::PLUS)
                .size(k.px(12.0))
                .text_color(theme.text_faint),
        );
    // The remote screen: a browser on the app's sign-in page, a terminal
    // running it, and a taskbar.
    let line = |width: f32, color: u32| {
        div()
            .flex_none()
            .w(k.px(width))
            .h(k.px(5.0))
            .rounded(k.px(2.0))
            .bg(gpui::rgb(color))
    };
    let field = || {
        div()
            .flex_none()
            .w(k.px(96.0))
            .h(k.px(11.0))
            .rounded(k.px(3.0))
            .border_1()
            .border_color(gpui::rgb(0xd4d7de))
    };
    let window_dot = |color: u32| div().size(k.px(4.0)).rounded_full().bg(gpui::rgb(color));
    let browser = div()
        .absolute()
        .left(k.px(10.0))
        .top(k.px(10.0))
        .w(k.px(178.0))
        .h(k.px(112.0))
        .flex()
        .flex_col()
        .rounded(k.px(5.0))
        .overflow_hidden()
        .bg(gpui::white())
        .shadow_md()
        .child(
            div()
                .flex_none()
                .h(k.px(15.0))
                .px(k.px(5.0))
                .flex()
                .items_center()
                .gap(k.px(3.0))
                .bg(gpui::rgb(0xe6e8ec))
                .child(window_dot(0xe0675c))
                .child(window_dot(0xe3b341))
                .child(window_dot(0x5fb36b))
                .child(
                    div()
                        .ml(k.px(5.0))
                        .flex_1()
                        .h(k.px(9.0))
                        .px(k.px(4.0))
                        .flex()
                        .items_center()
                        .rounded(k.px(3.0))
                        .bg(gpui::white())
                        .text_size(k.px(6.5))
                        .text_color(gpui::rgb(0x6b7180))
                        .child("localhost:3000"),
                ),
        )
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(k.px(5.0))
                .child(
                    div()
                        .text_size(k.px(9.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(gpui::rgb(0x23262e))
                        .child("Sign in"),
                )
                .child(field())
                .child(field())
                .child(
                    div()
                        .flex_none()
                        .w(k.px(96.0))
                        .h(k.px(12.0))
                        .rounded(k.px(3.0))
                        .bg(gpui::rgb(0x56aaa0)),
                ),
        );
    let prompt = |text: &'static str| {
        div()
            .flex()
            .gap(k.px(3.0))
            .child(div().text_color(gpui::rgb(0x6fcf7f)).child("$"))
            .child(text)
    };
    let terminal = div()
        .absolute()
        .right(k.px(10.0))
        .bottom(k.px(24.0))
        .w(k.px(124.0))
        .h(k.px(62.0))
        .p(k.px(6.0))
        .flex()
        .flex_col()
        .rounded(k.px(5.0))
        .overflow_hidden()
        .bg(gpui::rgb(0x15171c))
        .shadow_md()
        .font_family(theme.font_mono.clone())
        .text_size(k.px(7.0))
        .line_height(k.px(10.0))
        .text_color(gpui::rgb(0xc9ced8))
        .child(prompt("npm run dev"))
        .child(
            div()
                .text_color(gpui::rgb(0x8a91a0))
                .child("ready on :3000"),
        )
        .child(
            div()
                .text_color(gpui::rgb(0x8a91a0))
                .child("GET /sign-in 200"),
        )
        .child(prompt(""));
    let taskbar = div()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .h(k.px(14.0))
        .px(k.px(6.0))
        .flex()
        .items_center()
        .gap(k.px(4.0))
        .bg(gpui::rgb(0x1e222c))
        .child(line(14.0, 0x56aaa0))
        .child(line(14.0, 0x5b6274))
        .child(line(14.0, 0x5b6274));
    let screen = div()
        .relative()
        .flex_1()
        .m(k.px(8.0))
        .rounded(k.px(6.0))
        .overflow_hidden()
        .bg(gpui::rgb(0x3a4560))
        .child(browser)
        .child(terminal)
        .child(taskbar);
    let pane = div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .border_l_1()
        .border_color(theme.border)
        .child(tabs)
        .child(screen);
    let window = scene_panel(theme, k, DESKTOP_WINDOW_WIDTH, 12.0)
        .flex_none()
        .flex_row()
        .h(k.px(DESKTOP_WINDOW_HEIGHT))
        .overflow_hidden()
        .child(chat)
        .child(pane);
    div()
        .w(k.px(DESKTOP_WINDOW_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(window)
        .into_any_element()
}

/// Width and height of the PR feedback scene's panel in scene units.
const FEEDBACK_PANEL_WIDTH: f32 = 436.0;
const FEEDBACK_PANEL_HEIGHT: f32 = 206.0;

/// The PR view's Feedback section, laid out like the real one
/// (`pull_request_summary`): the thread count, an unresolved comment open
/// with its review diff, and a resolved one folded into a row.
fn pr_feedback_scene(theme: &Theme, k: Scale) -> AnyElement {
    let avatar = |color: u32| {
        div()
            .flex_none()
            .size(k.px(14.0))
            .rounded_full()
            .bg(gpui::rgb(color))
    };
    let card_header =
        |color: u32, author: &'static str, resolved: bool, location: Option<&'static str>| {
            div()
                .flex_none()
                .h(k.px(26.0))
                .px(k.px(10.0))
                .flex()
                .items_center()
                .gap(k.px(6.0))
                .text_size(k.px(11.5))
                .child(avatar(color))
                .child(
                    div()
                        .flex_none()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .child(author),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(k.px(10.5))
                        .text_color(if resolved {
                            theme.success
                        } else {
                            theme.warning
                        })
                        .child(if resolved { "Resolved" } else { "Unresolved" }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(theme.font_mono.clone())
                        .text_size(k.px(10.0))
                        .text_color(theme.text_muted)
                        .children(location),
                )
                .child(
                    icon(if resolved {
                        icons::ALT_ARROW_RIGHT
                    } else {
                        icons::ALT_ARROW_DOWN
                    })
                    .flex_none()
                    .size(k.px(12.0))
                    .text_color(theme.text_muted),
                )
        };
    // The review diff, like `review_hunk`: the commented line carries the
    // accent bar.
    let diff_row = |number: &'static str, sign: &'static str, text: &'static str| {
        let tint = match sign {
            "+" => Some(theme.diff_add),
            "-" => Some(theme.diff_del),
            _ => None,
        };
        div()
            .min_w_0()
            .flex()
            .border_l_2()
            .border_color(if sign == "+" {
                theme.accent
            } else {
                gpui::transparent_black()
            })
            .when_some(tint, |el, tint| el.bg(tint.opacity(0.12)))
            .child(
                div()
                    .flex_none()
                    .w(k.px(28.0))
                    .pr(k.px(6.0))
                    .flex()
                    .justify_end()
                    .text_color(theme.text_faint)
                    .child(number),
            )
            .child(
                div()
                    .flex_none()
                    .w(k.px(10.0))
                    .text_color(tint.unwrap_or(theme.text_faint))
                    .child(sign),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.text)
                    .child(text),
            )
    };
    let diff = div()
        .py(k.px(2.0))
        .flex()
        .flex_col()
        .border_t_1()
        .border_color(theme.border)
        .font_family(theme.font_mono.clone())
        .text_size(k.px(10.0))
        .line_height(k.px(15.0))
        .child(diff_row("41", " ", "let expires = token.expires_at;"))
        .child(diff_row("42", "-", "if now > expires {"))
        .child(diff_row("42", "+", "if now + SKEW >= expires {"));
    let card = || {
        div()
            .flex_none()
            .flex()
            .flex_col()
            .rounded(k.px(8.0))
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
    };
    let open = card()
        .child(card_header(0xc8a26c, "maya", false, None))
        .child(
            div()
                .px(k.px(10.0))
                .pb(k.px(4.0))
                .font_family(theme.font_mono.clone())
                .text_size(k.px(10.0))
                .text_color(theme.text_muted)
                .child("src/auth/session.rs:42"),
        )
        .child(
            div()
                .px(k.px(10.0))
                .py(k.px(6.0))
                .border_t_1()
                .border_color(theme.border)
                .text_size(k.px(11.5))
                .line_height(k.px(16.0))
                .text_color(theme.text)
                .child("Refresh the token a little before it expires, not after."),
        )
        .child(diff);
    let folded = card().child(card_header(0x808ec4, "lee", true, Some("auth/mod.rs:18")));
    let header = div()
        .flex_none()
        .flex()
        .items_center()
        .gap(k.px(6.0))
        .child(
            icon(icons::PULL_REQUEST)
                .flex_none()
                .size(k.px(13.0))
                .text_color(theme.text_muted),
        )
        .child(
            div()
                .flex_none()
                .text_size(k.px(12.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text)
                .child("Feedback"),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(k.px(10.5))
                .text_color(theme.warning)
                .child("Review threads: 1 unresolved · 1 resolved"),
        );
    let panel = scene_panel(theme, k, FEEDBACK_PANEL_WIDTH, 12.0)
        .flex_none()
        .h(k.px(FEEDBACK_PANEL_HEIGHT))
        .px(k.px(12.0))
        .py(k.px(10.0))
        .gap(k.px(8.0))
        .overflow_hidden()
        .child(header)
        .child(open)
        .child(folded);
    div()
        .w(k.px(FEEDBACK_PANEL_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(panel)
        .into_any_element()
}

/// Width and height of the steady-chat scene in scene units: the message,
/// its failed turn's row and the composer with a queued message.
const STEADY_WIDTH: f32 = 436.0;
const STEADY_HEIGHT: f32 = 196.0;

/// A cloud chat that doesn't get stuck: a turn that failed names why with
/// Retry (like `composer::cloud::unknown`), and a message sent while the
/// computer sleeps waits in the queue with its reason (`queue_render`)
/// instead of being refused.
fn steady_chat_scene(theme: &Theme, k: Scale) -> AnyElement {
    let ghost = |label: &'static str| {
        div()
            .flex_none()
            .h(k.px(26.0))
            .px(k.px(8.0))
            .flex()
            .items_center()
            .rounded(k.px(6.0))
            .text_size(k.px(11.0))
            .text_color(theme.text_muted)
            .child(label)
    };
    let retry = popover::solid_key(
        div()
            .flex_none()
            .h(k.px(26.0))
            .px(k.px(12.0))
            .flex()
            .items_center()
            .rounded(k.px(7.0))
            .text_size(k.px(11.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(popover::action_text(theme)),
        theme,
        popover::ActionTone::Primary,
        7.0 * k.0,
    )
    .child(div().relative().child("Retry"));
    let failed = scene_panel(theme, k, STEADY_WIDTH, 10.0)
        .flex_none()
        .flex_row()
        .items_center()
        .gap(k.px(10.0))
        .px(k.px(12.0))
        .py(k.px(10.0))
        .child(
            icon(icons::DANGER_TRIANGLE)
                .flex_none()
                .size(k.px(16.0))
                .text_color(theme.warning),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .truncate()
                        .text_size(k.px(12.5))
                        .line_height(k.px(18.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text_strong)
                        .child("Model at capacity"),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(k.px(11.0))
                        .line_height(k.px(16.0))
                        .text_color(theme.text_muted)
                        .child("Retry in a minute, or pick another model."),
                ),
        )
        .child(ghost("Dismiss"))
        .child(retry);
    // The queued message, held with its reason above the composer.
    let queued = div()
        .flex_none()
        .h(k.px(30.0))
        .px(k.px(12.0))
        .flex()
        .items_center()
        .gap(k.px(8.0))
        .border_b_1()
        .border_color(theme.border)
        .text_size(k.px(11.5))
        .child(
            icon(icons::CLOCK_CIRCLE)
                .flex_none()
                .size(k.px(13.0))
                .text_color(theme.text_muted),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(theme.text)
                .child("Then update the changelog"),
        )
        .child(
            div()
                .flex_none()
                .text_size(k.px(10.5))
                .text_color(theme.text_muted)
                .child("Sends when the computer wakes"),
        );
    let send = popover::solid_key(
        div()
            .flex_none()
            .size(k.px(28.0))
            .rounded(k.px(8.0))
            .flex()
            .items_center()
            .justify_center(),
        theme,
        popover::ActionTone::Primary,
        8.0 * k.0,
    )
    .child(
        icon(icons::ARROW_UP)
            .relative()
            .size(k.px(13.0))
            .text_color(popover::action_text(theme)),
    );
    let composer = scene_panel(theme, k, STEADY_WIDTH, 14.0)
        .flex_none()
        .overflow_hidden()
        .child(queued)
        .child(
            div()
                .h(k.px(48.0))
                .px(k.px(12.0))
                .flex()
                .items_center()
                .gap(k.px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(k.px(12.5))
                        .text_color(theme.text_faint)
                        .child("Ask for a change, or @ a file"),
                )
                .child(send),
        );
    // The message whose turn failed; a short stage crops it off the top.
    let request = div()
        .flex_none()
        .self_end()
        .px(k.px(12.0))
        .py(k.px(5.0))
        .rounded(k.px(12.0))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_dialog)
        .shadow_sm()
        .text_size(k.px(12.0))
        .line_height(k.px(18.0))
        .text_color(theme.text)
        .child("Fix the flaky login test");
    div()
        .w(k.px(STEADY_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(
            div()
                .flex_none()
                .h(k.px(STEADY_HEIGHT))
                .flex()
                .flex_col()
                .justify_end()
                .gap(k.px(8.0))
                .child(request)
                .child(failed)
                .child(composer),
        )
        .into_any_element()
}

/// Fast-attachments scene in scene units: the shrink note above a cloud
/// composer whose screenshots upload side by side.
const FAST_WIDTH: f32 = 436.0;
const FAST_NOTE_HEIGHT: f32 = 24.0;
const FAST_GAP: f32 = 8.0;
const FAST_UPLOAD_ROW: f32 = 30.0;
const FAST_STRIP_TOP: f32 = 16.0;
const FAST_THUMB: f32 = 52.0;
const FAST_INPUT_ROW: f32 = 48.0;
const FAST_HEIGHT: f32 = FAST_NOTE_HEIGHT
    + FAST_GAP
    + FAST_UPLOAD_ROW
    + FAST_STRIP_TOP
    + FAST_THUMB
    + FAST_INPUT_ROW
    + 2.0;
/// How far along each screenshot's upload is; 1.0 is finished.
const FAST_PROGRESS: [f32; 6] = [1.0, 1.0, 1.0, 0.82, 0.64, 0.4];

/// A cloud message with six screenshots, each shrunk and uploading at once,
/// laid out like the composer's staged strip (`render_image_strip`) under
/// the send's "Uploading N files" row.
fn fast_attachments_scene(theme: &Theme, k: Scale) -> AnyElement {
    // A screenshot thumbnail: a little window with a title bar and lines.
    let thumb = |ix: usize, progress: f32| {
        let dark = ix % 2 == 1;
        let page = if dark {
            mix(theme.surface_dialog, theme.text_strong, 0.78)
        } else {
            mix(theme.surface_dialog, theme.text_strong, 0.06)
        };
        let line = if dark {
            theme.surface_dialog.opacity(0.4)
        } else {
            theme.text_faint.opacity(0.45)
        };
        let bar = |width: f32| {
            div()
                .flex_none()
                .h(k.px(3.0))
                .w(k.px(width))
                .rounded(k.px(1.5))
                .bg(line)
        };
        let widths = [[30.0, 22.0, 26.0], [24.0, 32.0, 18.0], [28.0, 20.0, 30.0]][ix % 3];
        let done = progress >= 1.0;
        div()
            .flex_none()
            .relative()
            .size(k.px(FAST_THUMB))
            .rounded(k.px(8.0))
            .overflow_hidden()
            .border_1()
            .border_color(theme.border)
            .bg(page)
            .child(
                div()
                    .h(k.px(9.0))
                    .px(k.px(4.0))
                    .flex()
                    .items_center()
                    .gap(k.px(2.0))
                    .bg(line.opacity(0.35))
                    .children(
                        (0..3).map(|_| div().flex_none().size(k.px(3.0)).rounded_full().bg(line)),
                    ),
            )
            .child(
                div()
                    .pt(k.px(6.0))
                    .px(k.px(6.0))
                    .flex()
                    .flex_col()
                    .gap(k.px(4.0))
                    .children(widths.map(bar)),
            )
            .when(!done, |el| {
                el.child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(theme.surface_dialog.opacity(0.35)),
                )
                .child(
                    div()
                        .absolute()
                        .left(k.px(5.0))
                        .right(k.px(5.0))
                        .bottom(k.px(5.0))
                        .h(k.px(4.0))
                        .rounded(k.px(2.0))
                        .bg(theme.surface_dialog.opacity(0.85))
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(progress))
                                .rounded(k.px(2.0))
                                .bg(theme.accent),
                        ),
                )
            })
            .when(done, |el| {
                el.child(
                    div()
                        .absolute()
                        .right(k.px(4.0))
                        .bottom(k.px(4.0))
                        .size(k.px(14.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(theme.success)
                        .child(icon(icons::CHECK).size(k.px(9.0)).text_color(gpui::white())),
                )
            })
    };
    // Screenshots go at a fraction of their size: the shrink, above the
    // composer.
    let note = div()
        .flex_none()
        .self_end()
        .h(k.px(FAST_NOTE_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .gap(k.px(6.0))
        .rounded_full()
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_dialog)
        .shadow_sm()
        .text_size(k.px(11.0))
        .child(
            icon(icons::FAST_TIER)
                .flex_none()
                .size(k.px(12.0))
                .text_color(theme.accent),
        )
        .child(
            div()
                .flex_none()
                .text_color(theme.text_muted)
                .child("6 screenshots · 14 MB"),
        )
        .child(
            icon(icons::ALT_ARROW_RIGHT)
                .flex_none()
                .size(k.px(10.0))
                .text_color(theme.text_faint),
        )
        .child(
            div()
                .flex_none()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text)
                .child("2.8 MB"),
        );
    let upload = div()
        .flex_none()
        .h(k.px(FAST_UPLOAD_ROW))
        .px(k.px(12.0))
        .flex()
        .items_center()
        .gap(k.px(8.0))
        .border_b_1()
        .border_color(theme.border)
        .text_size(k.px(11.5))
        .child(
            icon(icons::UPLOAD)
                .flex_none()
                .size(k.px(13.0))
                .text_color(theme.text_muted),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(theme.text)
                .child("Uploading 6 files · 81%"),
        )
        .child(
            div()
                .flex_none()
                .text_size(k.px(10.5))
                .text_color(theme.text_muted)
                .child("All at once"),
        );
    let strip = div()
        .flex_none()
        .pt(k.px(FAST_STRIP_TOP))
        .px(k.px(12.0))
        .flex()
        .gap(k.px(8.0))
        .children(
            FAST_PROGRESS
                .iter()
                .enumerate()
                .map(|(ix, progress)| thumb(ix, *progress)),
        );
    let send = popover::solid_key(
        div()
            .flex_none()
            .size(k.px(28.0))
            .rounded(k.px(8.0))
            .flex()
            .items_center()
            .justify_center(),
        theme,
        popover::ActionTone::Primary,
        8.0 * k.0,
    )
    .child(
        icon(icons::ARROW_UP)
            .relative()
            .size(k.px(13.0))
            .text_color(popover::action_text(theme)),
    );
    let composer = scene_panel(theme, k, FAST_WIDTH, 14.0)
        .flex_none()
        .overflow_hidden()
        .child(upload)
        .child(strip)
        .child(
            div()
                .h(k.px(FAST_INPUT_ROW))
                .px(k.px(12.0))
                .flex()
                .items_center()
                .gap(k.px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(k.px(12.5))
                        .text_color(theme.text)
                        .child("Match the spacing in these screens"),
                )
                .child(send),
        );
    div()
        .w(k.px(FAST_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(
            div()
                .flex_none()
                .h(k.px(FAST_HEIGHT))
                .flex()
                .flex_col()
                .justify_end()
                .gap(k.px(FAST_GAP))
                .child(note)
                .child(composer),
        )
        .into_any_element()
}

/// Handoff scene in scene units: the paused cloud chat on the left, the
/// move between them, and the laptop it lands on.
const HANDOFF_WIDTH: f32 = 476.0;
const HANDOFF_CARD_WIDTH: f32 = 176.0;
const HANDOFF_CARD_HEIGHT: f32 = 150.0;
const HANDOFF_SCREEN_WIDTH: f32 = 180.0;
const HANDOFF_BASE_WIDTH: f32 = 208.0;
const HANDOFF_BASE_HEIGHT: f32 = 11.0;
const HANDOFF_HEIGHT: f32 = HANDOFF_CARD_HEIGHT + HANDOFF_BASE_HEIGHT;

/// A cloud chat handed off to a laptop from its computer menu (like
/// `cloud_conversation::handoff`): the cloud chat pauses, and the chat and
/// its uncommitted changes land under `~/zuse/cloud/handoff/…` on the
/// laptop, where it carries on.
fn handoff_scene(theme: &Theme, k: Scale) -> AnyElement {
    // Placeholder lines for the agent's reply.
    let lines = |widths: [f32; 3]| {
        div()
            .flex()
            .flex_col()
            .gap(k.px(5.0))
            .children(widths.map(|width| {
                div()
                    .flex_none()
                    .h(k.px(4.0))
                    .w(k.px(width))
                    .rounded(k.px(2.0))
                    .bg(theme.text_faint.opacity(0.35))
            }))
    };
    let bubble = || {
        div()
            .flex_none()
            .self_end()
            .px(k.px(9.0))
            .py(k.px(3.0))
            .rounded(k.px(9.0))
            .bg(theme.muted_fill())
            .text_size(k.px(10.5))
            .line_height(k.px(15.0))
            .text_color(theme.text)
            .child("Fix the flaky login test")
    };
    // The uncommitted work that travels with the chat.
    let changes = || {
        div()
            .flex_none()
            .h(k.px(26.0))
            .px(k.px(10.0))
            .flex()
            .items_center()
            .gap(k.px(6.0))
            .border_t_1()
            .border_color(theme.border)
            .text_size(k.px(10.5))
            .child(
                icon(icons::GIT_BRANCH)
                    .flex_none()
                    .size(k.px(11.0))
                    .text_color(theme.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.text_muted)
                    .child("3 files changed"),
            )
            .child(div().flex_none().text_color(theme.success).child("+42"))
            .child(div().flex_none().text_color(theme.danger).child("−8"))
    };
    let header = |glyph: &'static str, title: &'static str, status: AnyElement| {
        div()
            .flex_none()
            .h(k.px(28.0))
            .px(k.px(10.0))
            .flex()
            .items_center()
            .gap(k.px(6.0))
            .border_b_1()
            .border_color(theme.border)
            .text_size(k.px(11.0))
            .child(
                icon(glyph)
                    .flex_none()
                    .size(k.px(12.0))
                    .text_color(theme.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_strong)
                    .child(title),
            )
            .child(status)
    };
    let status = |glyph: &'static str, label: &'static str, color: gpui::Hsla| {
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(k.px(3.0))
            .text_size(k.px(10.0))
            .text_color(color)
            .child(icon(glyph).size(k.px(10.0)).text_color(color))
            .child(label)
            .into_any_element()
    };
    let cloud = scene_panel(theme, k, HANDOFF_CARD_WIDTH, 12.0)
        .flex_none()
        .h(k.px(HANDOFF_CARD_HEIGHT))
        .overflow_hidden()
        .child(header(
            icons::CLOUD,
            "Cloud",
            status(icons::MOON, "Paused", theme.text_muted),
        ))
        .child(
            div()
                .flex_1()
                .p(k.px(10.0))
                .flex()
                .flex_col()
                .gap(k.px(8.0))
                .opacity(0.55)
                .child(bubble())
                .child(lines([140.0, 116.0, 128.0])),
        )
        .child(changes());
    // The move: the menu's own row above a trail of dots into an arrow.
    let label = div()
        .flex_none()
        .h(k.px(22.0))
        .px(k.px(8.0))
        .flex()
        .items_center()
        .gap(k.px(4.0))
        .rounded_full()
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_dialog)
        .shadow_sm()
        .text_size(k.px(10.5))
        .text_color(theme.text)
        .child(
            icon(icons::LAPTOP)
                .size(k.px(11.0))
                .text_color(theme.text_muted),
        )
        .child("Hand off");
    let trail = div()
        .flex()
        .items_center()
        .gap(k.px(4.0))
        .children([0.25, 0.45, 0.7, 1.0].map(|alpha| {
            div()
                .flex_none()
                .size(k.px(4.0))
                .rounded_full()
                .bg(theme.accent.opacity(alpha))
        }))
        .child(
            icon(icons::ALT_ARROW_RIGHT)
                .flex_none()
                .size(k.px(14.0))
                .text_color(theme.accent),
        );
    let middle = div()
        .h(k.px(HANDOFF_CARD_HEIGHT))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(k.px(8.0))
        .child(label)
        .child(trail);
    // Where the code lands on the laptop.
    let path = div()
        .flex_none()
        .mx(k.px(10.0))
        .h(k.px(20.0))
        .px(k.px(6.0))
        .flex()
        .items_center()
        .gap(k.px(5.0))
        .rounded(k.px(6.0))
        .bg(theme.muted_fill())
        .text_size(k.px(9.5))
        .text_color(theme.text_muted)
        .child(
            icon(icons::FOLDER)
                .flex_none()
                .size(k.px(11.0))
                .text_color(theme.text_muted),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child("~/zuse/cloud/handoff/web"),
        );
    let screen = scene_panel(theme, k, HANDOFF_SCREEN_WIDTH, 12.0)
        .flex_none()
        .h(k.px(HANDOFF_CARD_HEIGHT))
        .rounded_b(k.px(3.0))
        .overflow_hidden()
        .child(header(
            icons::LAPTOP,
            "MacBook",
            status(icons::CHECK, "Moved", theme.success),
        ))
        .child(
            div()
                .flex_1()
                .pt(k.px(8.0))
                .flex()
                .flex_col()
                .gap(k.px(8.0))
                .child(path)
                .child(
                    div()
                        .px(k.px(10.0))
                        .flex()
                        .flex_col()
                        .gap(k.px(8.0))
                        .child(bubble())
                        .child(lines([144.0, 120.0, 96.0])),
                ),
        )
        .child(changes());
    // The laptop's base, with the notch where the lid opens.
    let base = div()
        .flex_none()
        .w(k.px(HANDOFF_BASE_WIDTH))
        .h(k.px(HANDOFF_BASE_HEIGHT))
        .flex()
        .justify_center()
        .rounded_t(k.px(2.0))
        .rounded_b(k.px(HANDOFF_BASE_HEIGHT / 2.0))
        .border_1()
        .border_color(theme.border_strong)
        .bg(mix(theme.surface_dialog, theme.text_strong, 0.22))
        .shadow_md()
        .child(
            div()
                .w(k.px(36.0))
                .h(k.px(3.0))
                .rounded_b(k.px(2.0))
                .bg(theme.border_strong),
        );
    let laptop = div()
        .flex_none()
        .flex()
        .flex_col()
        .items_center()
        .child(screen)
        .child(base);
    div()
        .w(k.px(HANDOFF_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(
            div()
                .flex_none()
                .h(k.px(HANDOFF_HEIGHT))
                .flex()
                .items_end()
                .child(div().flex_none().pb(k.px(HANDOFF_BASE_HEIGHT)).child(cloud))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pb(k.px(HANDOFF_BASE_HEIGHT))
                        .child(middle),
                )
                .child(laptop),
        )
        .into_any_element()
}

/// PR status scene in scene units: the pane's top bar over its status card.
const PR_STATUS_WIDTH: f32 = 436.0;
const PR_STATUS_BAR_HEIGHT: f32 = 38.0;
const PR_STATUS_ROW_HEIGHT: f32 = 40.0;
const PR_STATUS_ROWS: usize = 3;
/// The card: its rows, the two dividers, its padding and border.
const PR_STATUS_CARD_HEIGHT: f32 = PR_STATUS_ROW_HEIGHT * PR_STATUS_ROWS as f32 + 2.0 + 8.0 + 2.0;
const PR_STATUS_HEIGHT: f32 = PR_STATUS_BAR_HEIGHT + 12.0 + PR_STATUS_CARD_HEIGHT + 12.0;

/// The redesigned pull request pane (`pull_request_summary`): Merge in the
/// top bar, and the status card's comments, reviews and checks rows, where
/// what needs work carries a Fix that hands the repair to the chat.
fn pr_status_scene(theme: &Theme, k: Scale) -> AnyElement {
    let mark = |glyph: &'static str, color: gpui::Hsla| {
        icon(glyph).flex_none().size(k.px(15.0)).text_color(color)
    };
    let avatar = |color: u32| {
        div()
            .flex_none()
            .size(k.px(18.0))
            .rounded_full()
            .border_1()
            .border_color(theme.card_bg())
            .bg(gpui::rgb(color))
    };
    let avatars = |colors: &[u32]| {
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(k.px(3.0))
            .children(colors.iter().map(|&color| avatar(color)))
    };
    let fix = || {
        div()
            .flex_none()
            .h(k.px(22.0))
            .pl(k.px(11.0))
            .pr(k.px(7.0))
            .flex()
            .items_center()
            .gap(k.px(3.0))
            .rounded_full()
            .bg(theme.pill_bg())
            .text_size(k.px(11.0))
            .text_color(theme.text)
            .child("Fix")
            .child(
                icon(icons::ALT_ARROW_RIGHT)
                    .size(k.px(10.0))
                    .text_color(theme.text_muted),
            )
    };
    let row = |mark: gpui::Svg, label: &'static str| {
        div()
            .flex_none()
            .h(k.px(PR_STATUS_ROW_HEIGHT))
            .px(k.px(13.0))
            .flex()
            .items_center()
            .gap(k.px(9.0))
            .text_size(k.px(12.0))
            .child(mark)
            .child(
                div()
                    .flex_shrink(1.0)
                    .min_w_0()
                    .truncate()
                    .text_color(theme.text)
                    .child(label),
            )
    };
    let divider = || {
        div()
            .flex_none()
            .mx(k.px(13.0))
            .h(px(1.0))
            .bg(theme.card_divider())
    };
    let comments = row(mark(icons::CHAT_FILLED, theme.text_muted), "3 comments")
        .child(avatars(&[0xc8a26c, 0x808ec4]))
        .child(mark(icons::ALERT_CIRCLE_FILLED, theme.warning).size(k.px(13.0)))
        .child(div().flex_1())
        .child(fix());
    let reviews = row(mark(icons::CHECK_CIRCLE_FILLED, theme.success), "Approved")
        .child(avatars(&[0x808ec4]))
        .child(div().flex_1());
    let checks = row(
        mark(icons::CLOSE_CIRCLE_FILLED, theme.danger),
        "1 failing check",
    )
    .child(
        icon(icons::ALT_ARROW_DOWN)
            .flex_none()
            .size(k.px(12.0))
            .text_color(theme.text_muted),
    )
    .child(div().flex_1())
    .child(fix());
    let card = div()
        .flex_none()
        .py(k.px(4.0))
        .flex()
        .flex_col()
        .rounded(k.px(12.0))
        .border_1()
        .border_color(theme.card_border())
        .bg(theme.card_bg())
        .overflow_hidden()
        .child(comments)
        .child(divider())
        .child(reviews)
        .child(divider())
        .child(checks);
    let merge = div()
        .flex_none()
        .h(k.px(26.0))
        .px(k.px(11.0))
        .flex()
        .items_center()
        .gap(k.px(5.0))
        .rounded_full()
        .bg(theme.solid)
        .text_size(k.px(11.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme.on_solid)
        .child(
            icon(icons::GIT_MERGE)
                .size(k.px(12.0))
                .text_color(theme.on_solid),
        )
        .child("Merge")
        .child(
            icon(icons::ALT_ARROW_DOWN)
                .size(k.px(10.0))
                .text_color(theme.on_solid),
        );
    let bar = div()
        .flex_none()
        .h(k.px(PR_STATUS_BAR_HEIGHT))
        .px(k.px(12.0))
        .flex()
        .items_center()
        .gap(k.px(7.0))
        .border_b_1()
        .border_color(theme.border)
        .child(
            icon(icons::PULL_REQUEST)
                .flex_none()
                .size(k.px(13.0))
                .text_color(theme.success),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(k.px(12.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_strong)
                .child("Refresh tokens before they expire"),
        )
        .child(
            div()
                .flex_none()
                .text_size(k.px(11.0))
                .text_color(theme.text_muted)
                .child("#412"),
        )
        .child(merge);
    let panel = scene_panel(theme, k, PR_STATUS_WIDTH, 12.0)
        .flex_none()
        .h(k.px(PR_STATUS_HEIGHT))
        .overflow_hidden()
        .child(bar)
        .child(div().p(k.px(12.0)).flex().flex_col().child(card));
    div()
        .w(k.px(PR_STATUS_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(panel)
        .into_any_element()
}

/// Mid-turn handoff scene in scene units: this laptop's chat on the left,
/// the move between them, and the cloud computer it carries on in.
const MOVE_WIDTH: f32 = 476.0;
const MOVE_CARD_WIDTH: f32 = 180.0;
const MOVE_CARD_HEIGHT: f32 = 150.0;
const MOVE_HEIGHT: f32 = MOVE_CARD_HEIGHT + HANDOFF_BASE_HEIGHT;

/// A local chat handed off to Cloud mid-turn from its environment card: the
/// laptop's copy dims with Move back on its composer, and the cloud chat
/// picks up the interrupted turn with the queued messages that came along.
fn chat_move_scene(theme: &Theme, k: Scale) -> AnyElement {
    // Placeholder lines for the agent's reply.
    let lines = |widths: [f32; 2]| {
        div()
            .flex()
            .flex_col()
            .gap(k.px(5.0))
            .children(widths.map(|width| {
                div()
                    .flex_none()
                    .h(k.px(4.0))
                    .w(k.px(width))
                    .rounded(k.px(2.0))
                    .bg(theme.text_faint.opacity(0.35))
            }))
    };
    let bubble = || {
        div()
            .flex_none()
            .self_end()
            .px(k.px(9.0))
            .py(k.px(3.0))
            .rounded(k.px(9.0))
            .bg(theme.muted_fill())
            .text_size(k.px(10.5))
            .line_height(k.px(15.0))
            .text_color(theme.text)
            .child("Fix the flaky login test")
    };
    let header = |glyph: &'static str, title: &'static str, status: AnyElement| {
        div()
            .flex_none()
            .h(k.px(28.0))
            .px(k.px(10.0))
            .flex()
            .items_center()
            .gap(k.px(6.0))
            .border_b_1()
            .border_color(theme.border)
            .text_size(k.px(11.0))
            .child(
                icon(glyph)
                    .flex_none()
                    .size(k.px(12.0))
                    .text_color(theme.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_strong)
                    .child(title),
            )
            .child(status)
    };
    let status = |glyph: &'static str, label: &'static str, color: gpui::Hsla| {
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(k.px(3.0))
            .text_size(k.px(10.0))
            .text_color(color)
            .child(icon(glyph).size(k.px(10.0)).text_color(color))
            .child(label)
            .into_any_element()
    };
    // The laptop's composer, dimmed and read-only, offering the way back.
    let move_back = div()
        .flex_none()
        .h(k.px(30.0))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .gap(k.px(6.0))
        .border_t_1()
        .border_color(theme.border)
        .text_size(k.px(10.5))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(theme.text_faint)
                .child("Moved to Cloud"),
        )
        .child(
            div()
                .flex_none()
                .h(k.px(20.0))
                .px(k.px(8.0))
                .flex()
                .items_center()
                .rounded_full()
                .bg(theme.pill_bg())
                .text_size(k.px(10.0))
                .text_color(theme.text)
                .child("Move back"),
        );
    let screen = scene_panel(theme, k, MOVE_CARD_WIDTH, 12.0)
        .flex_none()
        .h(k.px(MOVE_CARD_HEIGHT))
        .rounded_b(k.px(3.0))
        .overflow_hidden()
        .child(header(
            icons::LAPTOP,
            "MacBook",
            status(icons::CLOUD, "Moved", theme.text_muted),
        ))
        .child(
            div()
                .flex_1()
                .p(k.px(10.0))
                .flex()
                .flex_col()
                .gap(k.px(8.0))
                .opacity(0.55)
                .child(bubble())
                .child(lines([140.0, 112.0])),
        )
        .child(move_back);
    // The laptop's base, with the notch where the lid opens.
    let base = div()
        .flex_none()
        .w(k.px(HANDOFF_BASE_WIDTH))
        .h(k.px(HANDOFF_BASE_HEIGHT))
        .flex()
        .justify_center()
        .rounded_t(k.px(2.0))
        .rounded_b(k.px(HANDOFF_BASE_HEIGHT / 2.0))
        .border_1()
        .border_color(theme.border_strong)
        .bg(mix(theme.surface_dialog, theme.text_strong, 0.22))
        .shadow_md()
        .child(
            div()
                .w(k.px(36.0))
                .h(k.px(3.0))
                .rounded_b(k.px(2.0))
                .bg(theme.border_strong),
        );
    let laptop = div()
        .flex_none()
        .flex()
        .flex_col()
        .items_center()
        .child(screen)
        .child(base);
    // The move: the Hand off menu's Cloud row above a trail of dots, with
    // the queued messages riding along under it.
    let label = div()
        .flex_none()
        .h(k.px(22.0))
        .px(k.px(8.0))
        .flex()
        .items_center()
        .gap(k.px(4.0))
        .rounded_full()
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_dialog)
        .shadow_sm()
        .text_size(k.px(10.5))
        .text_color(theme.text)
        .child(
            icon(icons::CLOUD)
                .size(k.px(11.0))
                .text_color(theme.text_muted),
        )
        .child("Hand off");
    let trail = div()
        .flex()
        .items_center()
        .gap(k.px(4.0))
        .children([0.25, 0.45, 0.7, 1.0].map(|alpha| {
            div()
                .flex_none()
                .size(k.px(4.0))
                .rounded_full()
                .bg(theme.accent.opacity(alpha))
        }))
        .child(
            icon(icons::ALT_ARROW_RIGHT)
                .flex_none()
                .size(k.px(14.0))
                .text_color(theme.accent),
        );
    let queued = div()
        .flex_none()
        .flex()
        .items_center()
        .gap(k.px(3.0))
        .text_size(k.px(10.0))
        .text_color(theme.text_muted)
        .child(
            icon(icons::STATUS_QUEUED)
                .size(k.px(10.0))
                .text_color(theme.text_muted),
        )
        .child("2 queued");
    let middle = div()
        .h(k.px(MOVE_CARD_HEIGHT))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(k.px(8.0))
        .child(label)
        .child(trail)
        .child(queued);
    // The cloud chat: the turn picks up where it stopped, and the carried
    // messages wait their turn behind it.
    let resumed = div()
        .flex_none()
        .flex()
        .items_center()
        .gap(k.px(5.0))
        .text_size(k.px(10.0))
        .text_color(theme.text_muted)
        .child(
            icon(icons::RESTART)
                .flex_none()
                .size(k.px(10.0))
                .text_color(theme.accent),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .child("Continuing after the move"),
        );
    let queue_row = |text: &'static str| {
        div()
            .flex_none()
            .h(k.px(22.0))
            .px(k.px(10.0))
            .flex()
            .items_center()
            .gap(k.px(6.0))
            .border_t_1()
            .border_color(theme.border)
            .text_size(k.px(10.0))
            .child(
                icon(icons::QUEUE_SEND)
                    .flex_none()
                    .size(k.px(10.0))
                    .text_color(theme.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.text_muted)
                    .child(text),
            )
    };
    let cloud = scene_panel(theme, k, MOVE_CARD_WIDTH, 12.0)
        .flex_none()
        .h(k.px(MOVE_CARD_HEIGHT))
        .overflow_hidden()
        .child(header(
            icons::CLOUD,
            "Cloud",
            status(icons::HALF_CIRCLE_FILLED, "Working", theme.accent),
        ))
        .child(
            div()
                .flex_1()
                .p(k.px(10.0))
                .flex()
                .flex_col()
                .gap(k.px(8.0))
                .child(bubble())
                .child(resumed)
                .child(lines([136.0, 96.0])),
        )
        .child(queue_row("Add a regression test"))
        .child(queue_row("Then open a PR"));
    div()
        .w(k.px(MOVE_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(
            div()
                .flex_none()
                .h(k.px(MOVE_HEIGHT))
                .flex()
                .items_end()
                .child(laptop)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pb(k.px(HANDOFF_BASE_HEIGHT))
                        .child(middle),
                )
                .child(div().flex_none().pb(k.px(HANDOFF_BASE_HEIGHT)).child(cloud)),
        )
        .into_any_element()
}

/// Team workspace scene in scene units: the workspace's bar over its members
/// on the left, and a shared chat above the pooled hours on the right.
const TEAM_WIDTH: f32 = 436.0;
const TEAM_BAR_HEIGHT: f32 = 36.0;
const TEAM_ROW_HEIGHT: f32 = 32.0;
const TEAM_MEMBERS: usize = 3;
const TEAM_GAP: f32 = 10.0;
const TEAM_PAD: f32 = 12.0;
/// The members card: its rows, the dividers between them, its padding and
/// border. The right column's two cards share this height.
const TEAM_CARD_HEIGHT: f32 =
    TEAM_ROW_HEIGHT * TEAM_MEMBERS as f32 + (TEAM_MEMBERS - 1) as f32 + 8.0 + 2.0;
const TEAM_MEMBERS_WIDTH: f32 = 196.0;
/// The shared chat card; the pool card takes the rest of the column.
const TEAM_SHARED_HEIGHT: f32 = 58.0;
const TEAM_HEIGHT: f32 = TEAM_BAR_HEIGHT + TEAM_PAD + TEAM_CARD_HEIGHT + TEAM_PAD;
/// Width of the pool meter's track in scene units.
const TEAM_METER_WIDTH: f32 = 182.0;
/// Each member's avatar colour and share of the pool.
const TEAM_POOL: [(u32, f32); 3] = [(0xc8a26c, 0.34), (0x808ec4, 0.2), (0x56aaa0, 0.12)];

/// A team workspace (`workspace_team`): its members and their roles, a chat
/// shared with the team to edit, and the one pool of hours split by who
/// sent each turn.
fn team_workspaces_scene(theme: &Theme, k: Scale) -> AnyElement {
    let avatar = |color: u32, size: f32| {
        div()
            .flex_none()
            .size(k.px(size))
            .rounded_full()
            .border_1()
            .border_color(theme.card_bg())
            .bg(gpui::rgb(color))
    };
    let card = || {
        div()
            .flex_none()
            .flex()
            .flex_col()
            .rounded(k.px(12.0))
            .border_1()
            .border_color(theme.card_border())
            .bg(theme.card_bg())
            .overflow_hidden()
    };
    let role = |label: &'static str, owner: bool| {
        let tag = div()
            .flex_none()
            .h(k.px(18.0))
            .px(k.px(7.0))
            .flex()
            .items_center()
            .rounded_full()
            .text_size(k.px(10.0));
        if owner {
            tag.bg(theme.accent_fill()).text_color(theme.text_strong)
        } else {
            tag.bg(theme.pill_bg()).text_color(theme.text_muted)
        }
        .child(label)
    };
    let member = |color: u32, name: &'static str, role: gpui::Div| {
        div()
            .flex_none()
            .h(k.px(TEAM_ROW_HEIGHT))
            .px(k.px(11.0))
            .flex()
            .items_center()
            .gap(k.px(8.0))
            .text_size(k.px(11.5))
            .child(avatar(color, 18.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.text)
                    .child(name),
            )
            .child(role)
    };
    let divider = || {
        div()
            .flex_none()
            .mx(k.px(11.0))
            .h(px(1.0))
            .bg(theme.card_divider())
    };
    let members = card()
        .w(k.px(TEAM_MEMBERS_WIDTH))
        .h(k.px(TEAM_CARD_HEIGHT))
        .py(k.px(4.0))
        .child(member(TEAM_POOL[0].0, "Maya", role("Owner", true)))
        .child(divider())
        .child(member(TEAM_POOL[1].0, "Sam", role("Developer", false)))
        .child(divider())
        .child(member(TEAM_POOL[2].0, "Lee", role("Member", false)));
    // A chat its creator shared to edit; Sam's message runs as Sam.
    let shared = card()
        .h(k.px(TEAM_SHARED_HEIGHT))
        .px(k.px(11.0))
        .justify_center()
        .gap(k.px(6.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(k.px(6.0))
                .text_size(k.px(11.5))
                .child(
                    icon(icons::CHAT_ROUND_LINE)
                        .flex_none()
                        .size(k.px(12.0))
                        .text_color(theme.text_muted),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text_strong)
                        .child("Fix the flaky login test"),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(k.px(5.0))
                .text_size(k.px(10.0))
                .text_color(theme.text_muted)
                .child(
                    div()
                        .flex_none()
                        .h(k.px(18.0))
                        .px(k.px(7.0))
                        .flex()
                        .items_center()
                        .gap(k.px(3.0))
                        .rounded_full()
                        .bg(theme.pill_bg())
                        .text_color(theme.text)
                        .child(
                            icon(icons::PEN)
                                .size(k.px(9.0))
                                .text_color(theme.text_muted),
                        )
                        .child("Can edit"),
                )
                .child(div().flex_1())
                .child(avatar(TEAM_POOL[1].0, 14.0))
                .child("sent by Sam"),
        );
    // One pool for the workspace, each member's use in their own colour.
    let meter = div()
        .flex_none()
        .w(k.px(TEAM_METER_WIDTH))
        .h(k.px(6.0))
        .flex()
        .gap(k.px(2.0))
        .rounded_full()
        .overflow_hidden()
        .children(TEAM_POOL.map(|(color, share)| {
            div()
                .flex_none()
                .h_full()
                .w(k.px(share * TEAM_METER_WIDTH))
                .bg(gpui::rgb(color))
        }))
        .child(div().flex_1().h_full().bg(theme.muted_fill()));
    let pool = card()
        .flex_1()
        .px(k.px(11.0))
        .justify_center()
        .gap(k.px(7.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(k.px(6.0))
                .text_size(k.px(11.0))
                .child(
                    icon(icons::CLOCK_CIRCLE)
                        .flex_none()
                        .size(k.px(12.0))
                        .text_color(theme.text_muted),
                )
                .child(
                    div()
                        .flex_1()
                        .text_color(theme.text)
                        .child("Shared vCPU-hours"),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(k.px(10.0))
                        .text_color(theme.text_muted)
                        .child("104 of 160"),
                ),
        )
        .child(meter);
    let badge = div()
        .flex_none()
        .size(k.px(20.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(k.px(6.0))
        .bg(theme.solid)
        .text_size(k.px(11.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme.on_solid)
        .child("A");
    let bar = div()
        .flex_none()
        .h(k.px(TEAM_BAR_HEIGHT))
        .px(k.px(12.0))
        .flex()
        .items_center()
        .gap(k.px(8.0))
        .border_b_1()
        .border_color(theme.border)
        .child(badge)
        .child(
            div()
                .flex_none()
                .text_size(k.px(12.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_strong)
                .child("Acme"),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(k.px(11.0))
                .text_color(theme.text_muted)
                .child("Workspace"),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(k.px(3.0))
                .children(TEAM_POOL.map(|(color, _)| avatar(color, 18.0))),
        )
        .child(
            div()
                .flex_none()
                .text_size(k.px(11.0))
                .text_color(theme.text_muted)
                .child("3 members"),
        );
    let panel = scene_panel(theme, k, TEAM_WIDTH, 12.0)
        .flex_none()
        .h(k.px(TEAM_HEIGHT))
        .overflow_hidden()
        .child(bar)
        .child(
            div()
                .p(k.px(TEAM_PAD))
                .flex()
                .gap(k.px(TEAM_GAP))
                .child(members)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(k.px(TEAM_CARD_HEIGHT))
                        .flex()
                        .flex_col()
                        .gap(k.px(8.0))
                        .child(shared)
                        .child(pool),
                ),
        );
    div()
        .w(k.px(TEAM_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(panel)
        .into_any_element()
}

/// Computers relay scene in scene units: one window, its sidebar listing
/// this computer's chats and the other computers' chats relayed into it,
/// and the selected relayed chat open beside it.
const RELAY_WIDTH: f32 = 436.0;
const RELAY_HEIGHT: f32 = 160.0;
const RELAY_SIDEBAR_WIDTH: f32 = 168.0;
const RELAY_PAD: f32 = 8.0;
const RELAY_LABEL_HEIGHT: f32 = 18.0;
const RELAY_ROW_HEIGHT: f32 = 24.0;
/// One computer per group: its label row and one chat row.
const RELAY_GROUPS: usize = 3;
const RELAY_GROUP_GAP: f32 = 4.0;
const RELAY_SIDEBAR_CONTENT: f32 = RELAY_PAD * 2.0
    + (RELAY_LABEL_HEIGHT + RELAY_ROW_HEIGHT) * RELAY_GROUPS as f32
    + RELAY_GROUP_GAP * (RELAY_GROUPS - 1) as f32;

/// One window in control (`computers`): the sidebar lists this Mac's chats
/// with the other computers' chats relayed in under their names, and
/// clicking one opens its chat here while this Mac stays the main computer.
fn computers_relay_scene(theme: &Theme, k: Scale) -> AnyElement {
    let label = |glyph: &'static str, name: &'static str| {
        div()
            .flex_none()
            .h(k.px(RELAY_LABEL_HEIGHT))
            .px(k.px(6.0))
            .flex()
            .items_center()
            .gap(k.px(5.0))
            .text_size(k.px(10.0))
            .text_color(theme.text_muted)
            .child(
                icon(glyph)
                    .flex_none()
                    .size(k.px(10.0))
                    .text_color(theme.text_muted),
            )
            .child(name)
    };
    let row = |title: &'static str, selected: bool| {
        div()
            .flex_none()
            .h(k.px(RELAY_ROW_HEIGHT))
            .px(k.px(8.0))
            .flex()
            .items_center()
            .rounded(k.px(6.0))
            .text_size(k.px(11.0))
            .text_color(theme.text)
            .when(selected, |s| {
                s.bg(theme.accent_fill()).text_color(theme.text_strong)
            })
            .child(div().flex_1().min_w_0().truncate().child(title))
    };
    let group = |glyph: &'static str, name: &'static str, title: &'static str, selected| {
        div()
            .flex()
            .flex_col()
            .child(label(glyph, name))
            .child(row(title, selected))
    };
    let sidebar = div()
        .flex_none()
        .w(k.px(RELAY_SIDEBAR_WIDTH))
        .h_full()
        .p(k.px(RELAY_PAD))
        .flex()
        .flex_col()
        .gap(k.px(RELAY_GROUP_GAP))
        .border_r_1()
        .border_color(theme.border)
        .child(group(
            icons::MONITOR,
            "This Mac",
            "Update the README",
            false,
        ))
        .child(group(
            icons::LAPTOP,
            "Studio Mac",
            "Fix the flaky login test",
            true,
        ))
        .child(group(icons::CLOUD, "Cloud", "Try the new parser", false));
    // Placeholder lines for the agent's reply.
    let lines = div()
        .flex()
        .flex_col()
        .gap(k.px(5.0))
        .children([150.0, 118.0].map(|width| {
            div()
                .flex_none()
                .h(k.px(4.0))
                .w(k.px(width))
                .rounded(k.px(2.0))
                .bg(theme.text_faint.opacity(0.35))
        }));
    let bubble = div()
        .flex_none()
        .self_end()
        .px(k.px(9.0))
        .py(k.px(3.0))
        .rounded(k.px(9.0))
        .bg(theme.muted_fill())
        .text_size(k.px(10.5))
        .line_height(k.px(15.0))
        .text_color(theme.text)
        .child("Run the tests again");
    // The chat names the computer it runs on; nothing else switches.
    let source = div()
        .flex_none()
        .h(k.px(18.0))
        .px(k.px(7.0))
        .flex()
        .items_center()
        .gap(k.px(3.0))
        .rounded_full()
        .bg(theme.pill_bg())
        .text_size(k.px(10.0))
        .text_color(theme.text)
        .child(
            icon(icons::LAPTOP)
                .size(k.px(10.0))
                .text_color(theme.text_muted),
        )
        .child("Studio Mac");
    let header = div()
        .flex_none()
        .h(k.px(30.0))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .gap(k.px(6.0))
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(k.px(11.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_strong)
                .child("Fix the flaky login test"),
        )
        .child(source);
    let composer = div()
        .flex_none()
        .mx(k.px(10.0))
        .mb(k.px(10.0))
        .h(k.px(28.0))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .rounded(k.px(9.0))
        .border_1()
        .border_color(theme.card_border())
        .bg(theme.card_bg())
        .text_size(k.px(10.5))
        .text_color(theme.text_faint)
        .child("Reply on Studio Mac");
    let chat = div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .child(header)
        .child(
            div()
                .flex_1()
                .p(k.px(10.0))
                .flex()
                .flex_col()
                .gap(k.px(8.0))
                .child(bubble)
                .child(lines),
        )
        .child(composer);
    let panel = scene_panel(theme, k, RELAY_WIDTH, 12.0)
        .flex_none()
        .h(k.px(RELAY_HEIGHT))
        .flex_row()
        .overflow_hidden()
        .child(sidebar)
        .child(chat);
    div()
        .w(k.px(RELAY_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(panel)
        .into_any_element()
}

/// Computers like cloud scene in scene units: one chat from another
/// computer open in this window, its tabs on that computer and a send
/// held until the computer comes back.
const LIKE_CLOUD_WIDTH: f32 = 380.0;
const LIKE_CLOUD_HEIGHT: f32 = 156.0;
const LIKE_CLOUD_TAB_HEIGHT: f32 = 28.0;
const LIKE_CLOUD_TAB_WIDTH: f32 = 150.0;
const LIKE_CLOUD_TABS: usize = 2;
const LIKE_CLOUD_HEADER_HEIGHT: f32 = 30.0;
const LIKE_CLOUD_COMPOSER_HEIGHT: f32 = 28.0;
const LIKE_CLOUD_BODY_MIN: f32 = 52.0;

/// Other computers like cloud chats (`computers-like-cloud`): a Studio
/// Mac chat opens here with its tabs on Studio Mac, and a message written
/// while it's offline waits to go out when it's back.
fn computers_like_cloud_scene(theme: &Theme, k: Scale) -> AnyElement {
    let tab = |title: &'static str, selected: bool| {
        div()
            .flex_none()
            .w(k.px(LIKE_CLOUD_TAB_WIDTH))
            .h_full()
            .px(k.px(9.0))
            .flex()
            .items_center()
            .gap(k.px(5.0))
            .border_r_1()
            .border_color(theme.border)
            .text_size(k.px(10.5))
            .text_color(theme.text_muted)
            .when(selected, |s| {
                s.bg(theme.muted_fill()).text_color(theme.text_strong)
            })
            .child(
                icon(icons::LAPTOP)
                    .flex_none()
                    .size(k.px(10.0))
                    .text_color(theme.text_muted),
            )
            .child(div().flex_1().min_w_0().truncate().child(title))
    };
    let tabs = div()
        .flex_none()
        .h(k.px(LIKE_CLOUD_TAB_HEIGHT))
        .flex()
        .flex_row()
        .border_b_1()
        .border_color(theme.border)
        .child(tab("Fix the flaky login test", true))
        .child(tab("Fork: add retry logs", false));
    // The chat names the computer it runs on, offline for now.
    let source = div()
        .flex_none()
        .h(k.px(18.0))
        .px(k.px(7.0))
        .flex()
        .items_center()
        .gap(k.px(3.0))
        .rounded_full()
        .bg(theme.pill_bg())
        .text_size(k.px(10.0))
        .text_color(theme.text_muted)
        .child(
            icon(icons::LAPTOP)
                .size(k.px(10.0))
                .text_color(theme.text_muted),
        )
        .child("Studio Mac · Offline");
    let header = div()
        .flex_none()
        .h(k.px(LIKE_CLOUD_HEADER_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .gap(k.px(6.0))
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(k.px(11.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_strong)
                .child("Fix the flaky login test"),
        )
        .child(source);
    let bubble = div()
        .flex_none()
        .self_end()
        .px(k.px(9.0))
        .py(k.px(3.0))
        .rounded(k.px(9.0))
        .bg(theme.muted_fill())
        .text_size(k.px(10.5))
        .line_height(k.px(15.0))
        .text_color(theme.text)
        .child("Run the tests again");
    let held = div()
        .flex_none()
        .self_end()
        .flex()
        .items_center()
        .gap(k.px(4.0))
        .text_size(k.px(9.5))
        .text_color(theme.text_faint)
        .child(
            icon(icons::CLOCK_CIRCLE)
                .size(k.px(10.0))
                .text_color(theme.text_faint),
        )
        .child("Sends when Studio Mac is back");
    let composer = div()
        .flex_none()
        .mx(k.px(10.0))
        .mb(k.px(10.0))
        .h(k.px(LIKE_CLOUD_COMPOSER_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .rounded(k.px(9.0))
        .border_1()
        .border_color(theme.card_border())
        .bg(theme.card_bg())
        .text_size(k.px(10.5))
        .text_color(theme.text_faint)
        .child("Reply on Studio Mac");
    let panel = scene_panel(theme, k, LIKE_CLOUD_WIDTH, 12.0)
        .flex_none()
        .h(k.px(LIKE_CLOUD_HEIGHT))
        .flex_col()
        .overflow_hidden()
        .child(tabs)
        .child(header)
        .child(
            div()
                .flex_1()
                .p(k.px(10.0))
                .flex()
                .flex_col()
                .justify_end()
                .gap(k.px(4.0))
                .child(bubble)
                .child(held),
        )
        .child(composer);
    div()
        .w(k.px(LIKE_CLOUD_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(panel)
        .into_any_element()
}

/// Local logins scene in scene units: this computer's agent logins,
/// signed in under whichever Zuse account is active.
const LOCAL_LOGINS_WIDTH: f32 = 340.0;
const LOCAL_LOGINS_HEIGHT: f32 = 132.0;
const LOCAL_LOGINS_HEADER_HEIGHT: f32 = 30.0;
const LOCAL_LOGINS_ROW_HEIGHT: f32 = 30.0;
const LOCAL_LOGINS_ROWS: usize = 2;
const LOCAL_LOGINS_FOOTER_HEIGHT: f32 = 22.0;

/// Your logins, as before (`local-logins`): the agents on this computer
/// stay signed in with its own logins after switching to a team workspace.
fn local_logins_scene(theme: &Theme, k: Scale) -> AnyElement {
    let row = |glyph: &'static str, name: &'static str| {
        div()
            .flex_none()
            .h(k.px(LOCAL_LOGINS_ROW_HEIGHT))
            .px(k.px(10.0))
            .flex()
            .items_center()
            .gap(k.px(6.0))
            .border_b_1()
            .border_color(theme.border)
            .child(
                icon(glyph)
                    .flex_none()
                    .size(k.px(11.0))
                    .text_color(theme.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(k.px(11.0))
                    .text_color(theme.text_strong)
                    .child(name),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(k.px(3.0))
                    .text_size(k.px(10.0))
                    .text_color(theme.success)
                    .child(
                        icon(icons::CHECK)
                            .size(k.px(10.0))
                            .text_color(theme.success),
                    )
                    .child("Signed in"),
            )
    };
    // The account switched to; the logins below don't change with it.
    let account = div()
        .flex_none()
        .h(k.px(18.0))
        .px(k.px(7.0))
        .flex()
        .items_center()
        .gap(k.px(3.0))
        .rounded_full()
        .bg(theme.pill_bg())
        .text_size(k.px(10.0))
        .text_color(theme.text_muted)
        .child("Team workspace")
        .child(
            icon(icons::ALT_ARROW_DOWN)
                .size(k.px(9.0))
                .text_color(theme.text_muted),
        );
    let header = div()
        .flex_none()
        .h(k.px(LOCAL_LOGINS_HEADER_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .gap(k.px(6.0))
        .border_b_1()
        .border_color(theme.border)
        .child(
            icon(icons::LAPTOP)
                .flex_none()
                .size(k.px(11.0))
                .text_color(theme.text_muted),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(k.px(11.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_strong)
                .child("This computer"),
        )
        .child(account);
    let footer = div()
        .flex_none()
        .h(k.px(LOCAL_LOGINS_FOOTER_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .text_size(k.px(9.5))
        .text_color(theme.text_faint)
        .child("Same logins on every Zuse account");
    let panel = scene_panel(theme, k, LOCAL_LOGINS_WIDTH, 12.0)
        .flex_none()
        .h(k.px(LOCAL_LOGINS_HEIGHT))
        .flex_col()
        .overflow_hidden()
        .child(header)
        .child(row(icons::AGENT, "Built-in agent"))
        .child(row(icons::TERMINAL, "Command-line agents"))
        .child(div().flex_1())
        .child(footer);
    div()
        .w(k.px(LOCAL_LOGINS_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(panel)
        .into_any_element()
}

/// Every workspace scene in scene units: the workspace switcher, with what
/// switches alongside the workspace.
const EVERY_WORKSPACE_WIDTH: f32 = 340.0;
const EVERY_WORKSPACE_HEIGHT: f32 = 132.0;
const EVERY_WORKSPACE_HEADER_HEIGHT: f32 = 30.0;
const EVERY_WORKSPACE_ROW_HEIGHT: f32 = 30.0;
const EVERY_WORKSPACE_ROWS: usize = 2;
const EVERY_WORKSPACE_FOOTER_HEIGHT: f32 = 22.0;

/// Every account, a workspace (`every-workspace`): the switcher lists the
/// workspaces this account works in, with the current one checked.
fn every_workspace_scene(theme: &Theme, k: Scale) -> AnyElement {
    let row = |name: &'static str, members: &'static str, current: bool| {
        div()
            .flex_none()
            .h(k.px(EVERY_WORKSPACE_ROW_HEIGHT))
            .px(k.px(10.0))
            .flex()
            .items_center()
            .gap(k.px(6.0))
            .border_b_1()
            .border_color(theme.border)
            .child(
                icon(icons::FOLDER_WITH_FILES)
                    .flex_none()
                    .size(k.px(11.0))
                    .text_color(theme.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(k.px(11.0))
                    .text_color(theme.text_strong)
                    .child(name),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(k.px(10.0))
                    .text_color(theme.text_faint)
                    .child(members),
            )
            .child(
                div()
                    .flex_none()
                    .w(k.px(12.0))
                    .flex()
                    .justify_end()
                    .when(current, |this| {
                        this.child(
                            icon(icons::CHECK)
                                .size(k.px(10.0))
                                .text_color(theme.success),
                        )
                    }),
            )
    };
    let header = div()
        .flex_none()
        .h(k.px(EVERY_WORKSPACE_HEADER_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .gap(k.px(6.0))
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(k.px(11.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_strong)
                .child("Workspaces"),
        )
        .child(
            div()
                .flex_none()
                .h(k.px(18.0))
                .px(k.px(7.0))
                .flex()
                .items_center()
                .gap(k.px(3.0))
                .rounded_full()
                .bg(theme.pill_bg())
                .text_size(k.px(10.0))
                .text_color(theme.text_muted)
                .child(
                    icon(icons::PLUS)
                        .size(k.px(9.0))
                        .text_color(theme.text_muted),
                )
                .child("Invite"),
        );
    let footer = div()
        .flex_none()
        .h(k.px(EVERY_WORKSPACE_FOOTER_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .text_size(k.px(9.5))
        .text_color(theme.text_faint)
        .child("Plugins, cloud accounts and chats switch with it");
    let panel = scene_panel(theme, k, EVERY_WORKSPACE_WIDTH, 12.0)
        .flex_none()
        .h(k.px(EVERY_WORKSPACE_HEIGHT))
        .flex_col()
        .overflow_hidden()
        .child(header)
        .child(row("Studio", "4 people", true))
        .child(row("Side project", "Just you", false))
        .child(div().flex_1())
        .child(footer);
    div()
        .w(k.px(EVERY_WORKSPACE_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(panel)
        .into_any_element()
}

/// A follow-up delivered while the cloud agent keeps working.
const RUNNING_TURN_WIDTH: f32 = 340.0;
const RUNNING_TURN_HEIGHT: f32 = 144.0;
const RUNNING_TURN_HEADER_HEIGHT: f32 = 30.0;
const RUNNING_TURN_MESSAGE_HEIGHT: f32 = 54.0;
const RUNNING_TURN_STATUS_HEIGHT: f32 = 38.0;

fn running_turn_scene(theme: &Theme, k: Scale) -> AnyElement {
    let header = div()
        .flex_none()
        .h(k.px(RUNNING_TURN_HEADER_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .gap(k.px(6.0))
        .border_b_1()
        .border_color(theme.border)
        .text_size(k.px(11.0))
        .text_color(theme.text_strong)
        .child(icon(icons::CLOUD).size(k.px(12.0)))
        .child("Working on your changes…");
    let message = div()
        .flex_none()
        .h(k.px(RUNNING_TURN_MESSAGE_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .child(
            div()
                .w_full()
                .px(k.px(10.0))
                .py(k.px(8.0))
                .rounded(k.px(8.0))
                .bg(theme.pill_bg())
                .text_size(k.px(11.0))
                .text_color(theme.text_strong)
                .child("Also make the buttons easier to read."),
        );
    let status = div()
        .flex_none()
        .h(k.px(RUNNING_TURN_STATUS_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .gap(k.px(6.0))
        .text_size(k.px(10.0))
        .text_color(theme.success)
        .child(icon(icons::CHECK).size(k.px(11.0)))
        .child("Delivered to the running turn");
    let panel = scene_panel(theme, k, RUNNING_TURN_WIDTH, 12.0)
        .flex_none()
        .h(k.px(RUNNING_TURN_HEIGHT))
        .flex_col()
        .overflow_hidden()
        .child(header)
        .child(message)
        .child(status);
    div()
        .w(k.px(RUNNING_TURN_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(panel)
        .into_any_element()
}

/// Cloud updates prepare in the background while messages keep arriving.
const BACKGROUND_UPDATES_WIDTH: f32 = 340.0;
const BACKGROUND_UPDATES_HEIGHT: f32 = 144.0;
const BACKGROUND_UPDATES_HEADER_HEIGHT: f32 = 30.0;
const BACKGROUND_UPDATES_MESSAGE_HEIGHT: f32 = 54.0;
const BACKGROUND_UPDATES_STATUS_HEIGHT: f32 = 38.0;

fn background_updates_scene(theme: &Theme, k: Scale) -> AnyElement {
    let header = div()
        .flex_none()
        .h(k.px(BACKGROUND_UPDATES_HEADER_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .gap(k.px(6.0))
        .border_b_1()
        .border_color(theme.border)
        .text_size(k.px(11.0))
        .text_color(theme.text_strong)
        .child(icon(icons::CLOUD).size(k.px(12.0)))
        .child("Cloud computer");
    let message = div()
        .flex_none()
        .h(k.px(BACKGROUND_UPDATES_MESSAGE_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .child(
            div()
                .w_full()
                .px(k.px(10.0))
                .py(k.px(8.0))
                .rounded(k.px(8.0))
                .bg(theme.pill_bg())
                .text_size(k.px(11.0))
                .text_color(theme.text_strong)
                .child("Preparing updates in the background…"),
        );
    let status = div()
        .flex_none()
        .h(k.px(BACKGROUND_UPDATES_STATUS_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .gap(k.px(6.0))
        .text_size(k.px(10.0))
        .text_color(theme.success)
        .child(icon(icons::CHECK).size(k.px(11.0)))
        .child("Your message was delivered");
    let panel = scene_panel(theme, k, BACKGROUND_UPDATES_WIDTH, 12.0)
        .flex_none()
        .h(k.px(BACKGROUND_UPDATES_HEIGHT))
        .flex_col()
        .overflow_hidden()
        .child(header)
        .child(message)
        .child(status);
    div()
        .w(k.px(BACKGROUND_UPDATES_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(panel)
        .into_any_element()
}

/// A new Cloud Intern gives each worker its own computer.
const CLOUD_INTERNS_WIDTH: f32 = 340.0;
const CLOUD_INTERNS_HEIGHT: f32 = 160.0;
const CLOUD_INTERNS_HEADER_HEIGHT: f32 = 30.0;
const CLOUD_INTERNS_RUN_ON_HEIGHT: f32 = 40.0;
const CLOUD_INTERNS_WORKERS_HEIGHT: f32 = 54.0;
const CLOUD_INTERNS_FOOTER_HEIGHT: f32 = 26.0;

fn cloud_interns_scene(theme: &Theme, k: Scale) -> AnyElement {
    let header = div()
        .flex_none()
        .h(k.px(CLOUD_INTERNS_HEADER_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .gap(k.px(6.0))
        .border_b_1()
        .border_color(theme.border)
        .text_size(k.px(11.0))
        .text_color(theme.text_strong)
        .child(icon(icons::FAST_TIER).size(k.px(12.0)))
        .child("New Intern");
    let run_on = div()
        .flex_none()
        .h(k.px(CLOUD_INTERNS_RUN_ON_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .justify_between()
        .text_size(k.px(11.0))
        .text_color(theme.text_muted)
        .child("Run on")
        .child(
            div()
                .px(k.px(10.0))
                .py(k.px(5.0))
                .rounded_full()
                .bg(theme.pill_bg())
                .flex()
                .items_center()
                .gap(k.px(5.0))
                .text_color(theme.text_strong)
                .child(icon(icons::CLOUD).size(k.px(12.0)))
                .child("Cloud")
                .child(icon(icons::CHECK).size(k.px(10.0))),
        );
    let workers = div()
        .flex_none()
        .h(k.px(CLOUD_INTERNS_WORKERS_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .gap(k.px(8.0))
        .children(["Worker 1", "Worker 2"].into_iter().map(|name| {
            div()
                .flex_1()
                .min_w_0()
                .rounded(k.px(8.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.pill_bg())
                .px(k.px(8.0))
                .flex()
                .items_center()
                .gap(k.px(8.0))
                .child(icon(icons::MONITOR).size(k.px(16.0)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(k.px(3.0))
                        .text_size(k.px(10.0))
                        .text_color(theme.text_strong)
                        .child(name)
                        .child(
                            div()
                                .text_size(k.px(9.0))
                                .text_color(theme.text_muted)
                                .child("Own computer"),
                        ),
                )
        }));
    let footer = div()
        .flex_none()
        .h(k.px(CLOUD_INTERNS_FOOTER_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .gap(k.px(5.0))
        .text_size(k.px(10.0))
        .text_color(theme.text_muted)
        .child(icon(icons::SETTINGS_MINIMALISTIC).size(k.px(10.0)))
        .child("Settings → Experimental → Interns");
    let panel = scene_panel(theme, k, CLOUD_INTERNS_WIDTH, 12.0)
        .flex_none()
        .h(k.px(CLOUD_INTERNS_HEIGHT))
        .flex_col()
        .overflow_hidden()
        .child(header)
        .child(run_on)
        .child(workers)
        .child(footer);
    div()
        .w(k.px(CLOUD_INTERNS_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(panel)
        .into_any_element()
}

/// A team's cloud Intern on its own computer, and one plan balance that covers
/// machine time and credit models.
const INTERNS_CREDITS_WIDTH: f32 = 340.0;
const INTERNS_CREDITS_HEIGHT: f32 = 160.0;
const INTERNS_CREDITS_INTERN_HEIGHT: f32 = 58.0;
const INTERNS_CREDITS_USAGE_HEIGHT: f32 = 76.0;

fn interns_and_credits_scene(theme: &Theme, k: Scale) -> AnyElement {
    let intern = div()
        .flex_none()
        .h(k.px(INTERNS_CREDITS_INTERN_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .gap(k.px(8.0))
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .flex_none()
                .size(k.px(28.0))
                .rounded(k.px(8.0))
                .bg(theme.pill_bg())
                .flex()
                .items_center()
                .justify_center()
                .child(icon(icons::AGENT).size(k.px(14.0))),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(k.px(3.0))
                .text_size(k.px(11.0))
                .text_color(theme.text_strong)
                .child("Release Intern")
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(k.px(4.0))
                        .text_size(k.px(9.0))
                        .text_color(theme.text_muted)
                        .child(icon(icons::MONITOR).size(k.px(10.0)))
                        .child("Own computer · shared with your team"),
                ),
        )
        .child(
            div()
                .flex_none()
                .text_color(theme.text_muted)
                .child(icon(icons::TRASH_BIN_MINIMALISTIC).size(k.px(12.0))),
        );
    let bar = |fraction: f32, color: gpui::Hsla| {
        div()
            .h_full()
            .w(k.px(fraction * (INTERNS_CREDITS_WIDTH - 20.0)))
            .bg(color)
    };
    let usage = div()
        .flex_none()
        .h(k.px(INTERNS_CREDITS_USAGE_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .flex_col()
        .justify_center()
        .gap(k.px(7.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .text_size(k.px(11.0))
                .text_color(theme.text_strong)
                .child("Cloud Max")
                .child(
                    div()
                        .text_color(theme.text_muted)
                        .child("310 of 400 vCPU-hours left"),
                ),
        )
        .child(
            div()
                .h(k.px(6.0))
                .w_full()
                .rounded_full()
                .overflow_hidden()
                .bg(theme.pill_bg())
                .flex()
                .child(bar(0.165, theme.accent))
                .child(bar(0.06, theme.accent.opacity(0.5))),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(k.px(5.0))
                .text_size(k.px(10.0))
                .text_color(theme.text_muted)
                .child(icon(icons::CLOUD_ACTIVITY).size(k.px(10.0)))
                .child("Machine time 66h · Models 24h"),
        );
    let panel = scene_panel(theme, k, INTERNS_CREDITS_WIDTH, 12.0)
        .flex_none()
        .h(k.px(INTERNS_CREDITS_HEIGHT))
        .flex_col()
        .overflow_hidden()
        .child(intern)
        .child(usage);
    div()
        .w(k.px(INTERNS_CREDITS_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(panel)
        .into_any_element()
}

/// Zuse in a browser tab: sign up and set up a workspace without installing.
const ZUSE_IN_BROWSER_WIDTH: f32 = 340.0;
const ZUSE_IN_BROWSER_HEIGHT: f32 = 160.0;
const ZUSE_IN_BROWSER_BAR_HEIGHT: f32 = 28.0;
const ZUSE_IN_BROWSER_ROW_HEIGHT: f32 = 26.0;
const ZUSE_IN_BROWSER_STEPS: [(&str, bool); 4] = [
    ("Sign up", true),
    ("Connect GitHub", true),
    ("Build base computer", true),
    ("Start a cloud chat", false),
];

/// A browser window's bar, on `address`.
fn browser_bar(theme: &Theme, k: Scale, height: f32, address: &'static str) -> gpui::Div {
    div()
        .flex_none()
        .h(k.px(height))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .gap(k.px(6.0))
        .border_b_1()
        .border_color(theme.border)
        .child(
            div().flex().gap(k.px(4.0)).children(
                (0..3).map(|_| div().size(k.px(6.0)).rounded_full().bg(theme.text_faint)),
            ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .px(k.px(8.0))
                .py(k.px(3.0))
                .rounded_full()
                .bg(theme.pill_bg())
                .flex()
                .items_center()
                .gap(k.px(5.0))
                .text_size(k.px(10.0))
                .text_color(theme.text_muted)
                .child(
                    icon(icons::GLOBE)
                        .flex_none()
                        .size(k.px(10.0))
                        .text_color(theme.text_muted),
                )
                .child(address),
        )
}

fn zuse_in_browser_scene(theme: &Theme, k: Scale) -> AnyElement {
    let address_bar = browser_bar(theme, k, ZUSE_IN_BROWSER_BAR_HEIGHT, "code.zuse.sh");
    let steps = div()
        .flex_none()
        .px(k.px(10.0))
        .py(k.px(5.0))
        .flex()
        .flex_col()
        .children(ZUSE_IN_BROWSER_STEPS.into_iter().map(|(label, done)| {
            div()
                .h(k.px(ZUSE_IN_BROWSER_ROW_HEIGHT))
                .flex()
                .items_center()
                .gap(k.px(8.0))
                .text_size(k.px(11.0))
                .text_color(if done {
                    theme.text_muted
                } else {
                    theme.text_strong
                })
                .child(
                    div()
                        .flex_none()
                        .size(k.px(14.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(done, |el| {
                            el.bg(theme.accent_fill())
                                .child(icon(icons::CHECK).size(k.px(9.0)))
                        })
                        .when(!done, |el| el.border_1().border_color(theme.accent)),
                )
                .child(label)
        }));
    let panel = scene_panel(theme, k, ZUSE_IN_BROWSER_WIDTH, 12.0)
        .flex_none()
        .h(k.px(ZUSE_IN_BROWSER_HEIGHT))
        .flex_col()
        .overflow_hidden()
        .child(address_bar)
        .child(steps);
    div()
        .w(k.px(ZUSE_IN_BROWSER_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(panel)
        .into_any_element()
}

/// Localhost from another computer: its page open here, over the servers it
/// runs, each with the port it has on this computer.
const LOCALHOST_HERE_WIDTH: f32 = 340.0;
const LOCALHOST_HERE_HEIGHT: f32 = 160.0;
const LOCALHOST_HERE_BAR_HEIGHT: f32 = 28.0;
const LOCALHOST_HERE_PAGE_HEIGHT: f32 = 60.0;
const LOCALHOST_HERE_ROW_HEIGHT: f32 = 26.0;
const LOCALHOST_HERE_SERVERS: [(&str, &str, bool); 2] = [
    ("web", "localhost:5173", true),
    ("api", "localhost:8787", false),
];

fn localhost_here_scene(theme: &Theme, k: Scale) -> AnyElement {
    // Placeholder lines for the page's own content.
    let page = div()
        .flex_none()
        .h(k.px(LOCALHOST_HERE_PAGE_HEIGHT))
        .px(k.px(14.0))
        .flex()
        .flex_col()
        .justify_center()
        .gap(k.px(7.0))
        .children(
            [(120.0, 8.0), (230.0, 4.0), (184.0, 4.0)].map(|(width, height)| {
                div()
                    .flex_none()
                    .h(k.px(height))
                    .w(k.px(width))
                    .rounded(k.px(height / 2.0))
                    .bg(theme.text_faint.opacity(0.35))
            }),
        );
    let servers = div()
        .flex_none()
        .px(k.px(10.0))
        .py(k.px(5.0))
        .flex()
        .flex_col()
        .border_t_1()
        .border_color(theme.border)
        .children(
            LOCALHOST_HERE_SERVERS
                .into_iter()
                .map(|(name, address, open)| {
                    div()
                        .h(k.px(LOCALHOST_HERE_ROW_HEIGHT))
                        .px(k.px(6.0))
                        .flex()
                        .items_center()
                        .gap(k.px(8.0))
                        .rounded(k.px(6.0))
                        .text_size(k.px(11.0))
                        .text_color(if open {
                            theme.text_strong
                        } else {
                            theme.text_muted
                        })
                        .when(open, |row| row.bg(theme.accent_fill()))
                        .child(
                            icon(icons::LAPTOP)
                                .flex_none()
                                .size(k.px(11.0))
                                .text_color(theme.text_muted),
                        )
                        .child("Studio Mac")
                        .child(div().text_color(theme.text_muted).child(name))
                        .child(div().flex_1())
                        .child(div().flex_none().child(address))
                }),
        );
    let panel = scene_panel(theme, k, LOCALHOST_HERE_WIDTH, 12.0)
        .flex_none()
        .h(k.px(LOCALHOST_HERE_HEIGHT))
        .flex_col()
        .overflow_hidden()
        .child(browser_bar(
            theme,
            k,
            LOCALHOST_HERE_BAR_HEIGHT,
            LOCALHOST_HERE_SERVERS[0].1,
        ))
        .child(page)
        .child(servers);
    div()
        .w(k.px(LOCALHOST_HERE_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(panel)
        .into_any_element()
}

/// A short connection drop: the agent's work goes on across it.
const SHORT_DROP_WIDTH: f32 = 320.0;
const SHORT_DROP_HEIGHT: f32 = 132.0;
const SHORT_DROP_ROW_HEIGHT: f32 = 36.0;
const SHORT_DROP_PAD: f32 = 12.0;

fn short_drop_scene(theme: &Theme, k: Scale) -> AnyElement {
    let rows = [
        (icons::AGENT, "Running the tests", "2:14", true),
        (icons::WIFI_OFF, "No connection", "40 s", false),
        (icons::AGENT, "Still running the tests", "2:54", true),
    ];
    let panel = scene_panel(theme, k, SHORT_DROP_WIDTH, 12.0)
        .flex_none()
        .h(k.px(SHORT_DROP_HEIGHT))
        .px(k.px(14.0))
        .py(k.px(SHORT_DROP_PAD))
        .flex_col()
        .overflow_hidden()
        .children(rows.map(|(glyph, label, time, working)| {
            let color = if working {
                theme.text_strong
            } else {
                theme.text_muted
            };
            div()
                .flex_none()
                .h(k.px(SHORT_DROP_ROW_HEIGHT))
                .flex()
                .items_center()
                .gap(k.px(9.0))
                .text_size(k.px(12.0))
                .text_color(color)
                .child(icon(glyph).flex_none().size(k.px(13.0)).text_color(color))
                .child(label)
                .child(div().flex_1())
                .child(
                    div()
                        .flex_none()
                        .text_size(k.px(11.0))
                        .text_color(theme.text_muted)
                        .child(time),
                )
        }));
    div()
        .w(k.px(SHORT_DROP_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(panel)
        .into_any_element()
}

/// A chat moved to another account: the first is out of usage, the picked one
/// carries the same chat on.
const SWITCH_ACCOUNT_WIDTH: f32 = 320.0;
const SWITCH_ACCOUNT_HEIGHT: f32 = 132.0;
const SWITCH_ACCOUNT_ROW_HEIGHT: f32 = 36.0;
const SWITCH_ACCOUNT_PAD: f32 = 12.0;

fn switch_account_scene(theme: &Theme, k: Scale) -> AnyElement {
    let rows = [
        (icons::CLAUDE_MARK, "Work", Some("Limit reached"), false),
        (icons::CLAUDE_MARK, "Home", None, true),
        (icons::AGENT, "Going on with the tests", Some("0:08"), true),
    ];
    let panel = scene_panel(theme, k, SWITCH_ACCOUNT_WIDTH, 12.0)
        .flex_none()
        .h(k.px(SWITCH_ACCOUNT_HEIGHT))
        .px(k.px(14.0))
        .py(k.px(SWITCH_ACCOUNT_PAD))
        .flex_col()
        .overflow_hidden()
        .children(rows.map(|(glyph, label, note, on)| {
            let color = if on {
                theme.text_strong
            } else {
                theme.text_muted
            };
            let end = match note {
                Some(note) => div()
                    .text_size(k.px(11.0))
                    .text_color(theme.text_muted)
                    .child(note)
                    .into_any_element(),
                None => icon(icons::CHECK)
                    .size(k.px(13.0))
                    .text_color(color)
                    .into_any_element(),
            };
            div()
                .flex_none()
                .h(k.px(SWITCH_ACCOUNT_ROW_HEIGHT))
                .flex()
                .items_center()
                .gap(k.px(9.0))
                .text_size(k.px(12.0))
                .text_color(color)
                .child(icon(glyph).flex_none().size(k.px(13.0)).text_color(color))
                .child(label)
                .child(div().flex_1())
                .child(div().flex_none().child(end))
        }));
    div()
        .w(k.px(SWITCH_ACCOUNT_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(panel)
        .into_any_element()
}

/// A message box while someone dictates: the words so far, and below them the
/// microphone, its level and where the audio stays.
const DICTATION_WIDTH: f32 = 340.0;
const DICTATION_HEIGHT: f32 = 124.0;
const DICTATION_TEXT_HEIGHT: f32 = 22.0;
const DICTATION_FOOT_HEIGHT: f32 = 36.0;
const DICTATION_PAD: f32 = 14.0;
/// The level's bars, none taller than their row.
const DICTATION_BARS: [f32; 17] = [
    4.0, 7.0, 12.0, 18.0, 10.0, 6.0, 14.0, 21.0, 16.0, 9.0, 5.0, 11.0, 19.0, 13.0, 8.0, 5.0, 4.0,
];

fn dictation_scene(theme: &Theme, k: Scale) -> AnyElement {
    let line = |text: &'static str| {
        div()
            .flex_none()
            .h(k.px(DICTATION_TEXT_HEIGHT))
            .text_size(k.px(13.0))
            .text_color(theme.text_strong)
            .child(text)
    };
    let level = div()
        .flex()
        .items_center()
        .gap(k.px(3.0))
        .children(DICTATION_BARS.map(|height| {
            div()
                .flex_none()
                .w(k.px(3.0))
                .h(k.px(height))
                .rounded(k.px(1.5))
                .bg(theme.accent)
        }));
    let panel = scene_panel(theme, k, DICTATION_WIDTH, 14.0)
        .flex_none()
        .h(k.px(DICTATION_HEIGHT))
        .p(k.px(DICTATION_PAD))
        .flex_col()
        .overflow_hidden()
        .child(line("Find out why the upload fails on slow"))
        .child(line("connections, then write a test for it"))
        .child(div().flex_1())
        .child(
            div()
                .flex_none()
                .h(k.px(DICTATION_FOOT_HEIGHT))
                .flex()
                .items_center()
                .gap(k.px(10.0))
                .child(
                    icon(icons::MICROPHONE)
                        .flex_none()
                        .size(k.px(16.0))
                        .text_color(theme.text_strong),
                )
                .child(level)
                .child(div().flex_1())
                .child(
                    div()
                        .flex_none()
                        .text_size(k.px(11.0))
                        .text_color(theme.text_muted)
                        .child("On this computer"),
                ),
        );
    div()
        .w(k.px(DICTATION_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(panel)
        .into_any_element()
}

/// Interns in a Slack thread: a teammate asks an Intern by name, it answers in
/// the thread with Slack's own formatting, and its running threads sit in the
/// strip above the Intern's composer.
const SLACK_INTERNS_WIDTH: f32 = 340.0;
const SLACK_INTERNS_HEIGHT: f32 = 160.0;
const SLACK_INTERNS_HEADER_HEIGHT: f32 = 28.0;
const SLACK_INTERNS_ASK_HEIGHT: f32 = 36.0;
const SLACK_INTERNS_REPLY_HEIGHT: f32 = 58.0;
const SLACK_INTERNS_STRIP_HEIGHT: f32 = 32.0;
const SLACK_INTERNS_THREADS: [(&str, bool); 2] = [("Fix flaky test", true), ("Bump deps", false)];

fn slack_interns_scene(theme: &Theme, k: Scale) -> AnyElement {
    let avatar = |intern: bool| {
        div()
            .flex_none()
            .size(k.px(22.0))
            .rounded(k.px(6.0))
            .flex()
            .items_center()
            .justify_center()
            .text_size(k.px(10.0))
            .text_color(theme.text_strong)
            .when(intern, |el| {
                el.bg(theme.accent_fill())
                    .child(icon(icons::AGENT).size(k.px(12.0)))
            })
            .when(!intern, |el| el.bg(theme.pill_bg()).child("M"))
    };
    let name = |label: &'static str| {
        div()
            .text_size(k.px(10.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text_strong)
            .child(label)
    };
    let header = div()
        .flex_none()
        .h(k.px(SLACK_INTERNS_HEADER_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .justify_between()
        .border_b_1()
        .border_color(theme.border)
        .text_size(k.px(11.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(k.px(6.0))
                .text_color(theme.text_strong)
                .child(icon(icons::CHAT_ROUND_LINE).size(k.px(12.0)))
                .child("# eng"),
        )
        .child(
            div()
                .text_size(k.px(10.0))
                .text_color(theme.text_muted)
                .child("Thread"),
        );
    let ask = div()
        .flex_none()
        .h(k.px(SLACK_INTERNS_ASK_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .gap(k.px(8.0))
        .child(avatar(false))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(k.px(2.0))
                .child(name("Maya"))
                .child(
                    div()
                        .flex()
                        .gap(k.px(4.0))
                        .text_size(k.px(11.0))
                        .child(div().text_color(theme.accent).child("@Zuse Atlas"))
                        .child(div().text_color(theme.text).child("check CI")),
                ),
        )
        .child(
            div()
                .flex_none()
                .px(k.px(6.0))
                .py(k.px(2.0))
                .rounded_full()
                .border_1()
                .border_color(theme.accent)
                .bg(theme.accent_fill())
                .flex()
                .items_center()
                .gap(k.px(3.0))
                .text_size(k.px(9.0))
                .text_color(theme.text_strong)
                .child(icon(icons::CHECK).size(k.px(9.0)))
                .child("1"),
        );
    let reply = div()
        .flex_none()
        .h(k.px(SLACK_INTERNS_REPLY_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_start()
        .pt(k.px(4.0))
        .gap(k.px(8.0))
        .child(avatar(true))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(k.px(3.0))
                .child(name("Atlas"))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(k.px(4.0))
                        .text_size(k.px(11.0))
                        .text_color(theme.text)
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme.text_strong)
                                .child("CI is green"),
                        )
                        .child("on")
                        .child(
                            div()
                                .px(k.px(4.0))
                                .rounded(k.px(3.0))
                                .bg(theme.pill_bg())
                                .font_family(theme.font_mono.clone())
                                .text_size(k.px(10.0))
                                .child("main"),
                        ),
                )
                .child(
                    div()
                        .text_size(k.px(10.0))
                        .text_color(theme.text_muted)
                        .child("3 checks passed · 1 flaky test re-run"),
                ),
        );
    let strip = div()
        .flex_none()
        .h(k.px(SLACK_INTERNS_STRIP_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .gap(k.px(6.0))
        .border_t_1()
        .border_color(theme.border)
        .text_size(k.px(10.0))
        .children(SLACK_INTERNS_THREADS.into_iter().map(|(label, working)| {
            div()
                .flex_none()
                .px(k.px(8.0))
                .py(k.px(3.0))
                .rounded_full()
                .bg(theme.pill_bg())
                .flex()
                .items_center()
                .gap(k.px(5.0))
                .text_color(theme.text_strong)
                .child(
                    div()
                        .flex_none()
                        .size(k.px(6.0))
                        .rounded_full()
                        .when(working, |el| el.bg(theme.accent))
                        .when(!working, |el| el.bg(theme.text_faint)),
                )
                .child(label)
        }))
        .child(div().text_color(theme.text_muted).child("+2"));
    let panel = scene_panel(theme, k, SLACK_INTERNS_WIDTH, 12.0)
        .flex_none()
        .h(k.px(SLACK_INTERNS_HEIGHT))
        .flex_col()
        .overflow_hidden()
        .child(header)
        .child(ask)
        .child(reply)
        .child(div().flex_1())
        .child(strip);
    div()
        .w(k.px(SLACK_INTERNS_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(panel)
        .into_any_element()
}

/// A cloud Intern ready to work: it opens in the Intern view, asks its first
/// question on its own, and its worker thread runs in the strip below.
const INTERN_READY_WIDTH: f32 = 340.0;
const INTERN_READY_HEIGHT: f32 = 160.0;
const INTERN_READY_HEADER_HEIGHT: f32 = 28.0;
const INTERN_READY_QUESTION_HEIGHT: f32 = 84.0;
const INTERN_READY_STRIP_HEIGHT: f32 = 32.0;
const INTERN_READY_OPTIONS: [(&str, bool); 2] = [
    ("Fix the flaky test", true),
    ("Review open pull requests", false),
];

fn intern_ready_scene(theme: &Theme, k: Scale) -> AnyElement {
    let header = div()
        .flex_none()
        .h(k.px(INTERN_READY_HEADER_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .justify_between()
        .border_b_1()
        .border_color(theme.border)
        .text_size(k.px(11.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(k.px(6.0))
                .text_color(theme.text_strong)
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(
                    div()
                        .flex_none()
                        .size(k.px(18.0))
                        .rounded(k.px(5.0))
                        .bg(theme.accent_fill())
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(icons::AGENT).size(k.px(11.0))),
                )
                .child("Atlas"),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(k.px(4.0))
                .text_size(k.px(10.0))
                .text_color(theme.text_muted)
                .child(icon(icons::CLOUD).size(k.px(11.0)))
                .child("Cloud"),
        );
    let option = |index: usize, label: &'static str, picked: bool| {
        div()
            .flex()
            .items_center()
            .gap(k.px(6.0))
            .px(k.px(6.0))
            .py(k.px(3.0))
            .rounded(k.px(6.0))
            .text_size(k.px(10.0))
            .text_color(theme.text_strong)
            .when(picked, |el| el.bg(theme.accent_fill()))
            .child(
                div()
                    .flex_none()
                    .size(k.px(14.0))
                    .rounded(k.px(4.0))
                    .bg(theme.pill_bg())
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(k.px(9.0))
                    .child((index + 1).to_string()),
            )
            .child(div().flex_1().min_w_0().child(label))
            .when(picked, |el| el.child(icon(icons::CHECK).size(k.px(10.0))))
    };
    let question = div()
        .flex_none()
        .h(k.px(INTERN_READY_QUESTION_HEIGHT))
        .px(k.px(10.0))
        .pt(k.px(8.0))
        .child(
            div()
                .w_full()
                .px(k.px(8.0))
                .py(k.px(6.0))
                .rounded(k.px(8.0))
                .border_1()
                .border_color(theme.border)
                .flex()
                .flex_col()
                .gap(k.px(4.0))
                .child(
                    div()
                        .text_size(k.px(11.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text_strong)
                        .child("Where should we start?"),
                )
                .children(
                    INTERN_READY_OPTIONS
                        .into_iter()
                        .enumerate()
                        .map(|(index, (label, picked))| option(index, label, picked)),
                ),
        );
    let strip = div()
        .flex_none()
        .h(k.px(INTERN_READY_STRIP_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .gap(k.px(6.0))
        .border_t_1()
        .border_color(theme.border)
        .text_size(k.px(10.0))
        .child(
            div()
                .flex_none()
                .px(k.px(8.0))
                .py(k.px(3.0))
                .rounded_full()
                .bg(theme.pill_bg())
                .flex()
                .items_center()
                .gap(k.px(5.0))
                .text_color(theme.text_strong)
                .child(
                    div()
                        .flex_none()
                        .size(k.px(6.0))
                        .rounded_full()
                        .bg(theme.accent),
                )
                .child("Fix flaky test"),
        )
        .child(div().text_color(theme.text_muted).child("Own computer"));
    let panel = scene_panel(theme, k, INTERN_READY_WIDTH, 12.0)
        .flex_none()
        .h(k.px(INTERN_READY_HEIGHT))
        .flex_col()
        .overflow_hidden()
        .child(header)
        .child(question)
        .child(div().flex_1())
        .child(strip);
    div()
        .w(k.px(INTERN_READY_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(panel)
        .into_any_element()
}

/// An Intern that just set up an automation: its reply, then the muted
/// "Created automation" row with the automation's name, already on.
const AUTOMATION_CREATED_WIDTH: f32 = 340.0;
const AUTOMATION_CREATED_HEIGHT: f32 = 130.0;
const AUTOMATION_CREATED_HEADER_HEIGHT: f32 = 28.0;
const AUTOMATION_CREATED_REPLY_HEIGHT: f32 = 58.0;
const AUTOMATION_CREATED_ROW_HEIGHT: f32 = 30.0;

fn automation_created_scene(theme: &Theme, k: Scale) -> AnyElement {
    let header = div()
        .flex_none()
        .h(k.px(AUTOMATION_CREATED_HEADER_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .justify_between()
        .border_b_1()
        .border_color(theme.border)
        .text_size(k.px(11.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(k.px(6.0))
                .text_color(theme.text_strong)
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(
                    div()
                        .flex_none()
                        .size(k.px(18.0))
                        .rounded(k.px(5.0))
                        .bg(theme.accent_fill())
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(icons::AGENT).size(k.px(11.0))),
                )
                .child("Atlas"),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(k.px(4.0))
                .text_size(k.px(10.0))
                .text_color(theme.text_muted)
                .child(icon(icons::CLOUD).size(k.px(11.0)))
                .child("Cloud"),
        );
    let reply = div()
        .flex_none()
        .h(k.px(AUTOMATION_CREATED_REPLY_HEIGHT))
        .px(k.px(10.0))
        .pt(k.px(10.0))
        .text_size(k.px(11.0))
        .text_color(theme.text_strong)
        .child("Every morning I'll check the site and post what changed in this chat.");
    let dot = || {
        div()
            .flex_none()
            .text_color(theme.text_muted.opacity(0.6))
            .child("·")
    };
    let row = div()
        .flex_none()
        .h(k.px(AUTOMATION_CREATED_ROW_HEIGHT))
        .px(k.px(10.0))
        .flex()
        .items_center()
        .gap(k.px(6.0))
        .text_size(k.px(10.0))
        .text_color(theme.text_muted)
        .child(div().flex_none().child("Created automation"))
        .child(dot())
        .child(icon(icons::CLOCK_CIRCLE).size(k.px(11.0)).flex_none())
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(theme.text)
                .child("Morning site check"),
        );
    let panel = scene_panel(theme, k, AUTOMATION_CREATED_WIDTH, 12.0)
        .flex_none()
        .h(k.px(AUTOMATION_CREATED_HEIGHT))
        .flex_col()
        .overflow_hidden()
        .child(header)
        .child(reply)
        .child(row)
        .child(div().flex_1());
    div()
        .w(k.px(AUTOMATION_CREATED_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(panel)
        .into_any_element()
}

/// The sidebar's icon rail: sections down the left edge, Threads selected,
/// and beside it the quieter list, one line per thread.
const ICON_RAIL_WIDTH: f32 = 300.0;
const ICON_RAIL_HEIGHT: f32 = 150.0;
const ICON_RAIL_COLUMN: f32 = 40.0;

fn icon_rail_scene(theme: &Theme, k: Scale) -> AnyElement {
    let button = |glyph: &'static str, selected: bool| {
        div()
            .flex_none()
            .size(k.px(26.0))
            .rounded(k.px(7.0))
            .flex()
            .items_center()
            .justify_center()
            .when(selected, |d| d.bg(theme.accent_fill()))
            .text_color(if selected {
                theme.text_strong
            } else {
                theme.text_muted
            })
            .child(icon(glyph).size(k.px(13.0)))
    };
    let rail = div()
        .flex_none()
        .w(k.px(ICON_RAIL_COLUMN))
        .h_full()
        .pt(k.px(10.0))
        .flex()
        .flex_col()
        .items_center()
        .gap(k.px(6.0))
        .border_r_1()
        .border_color(theme.border)
        .child(button(icons::CHAT_ROUND_LINE, true))
        .child(button(icons::BOT, false))
        .child(button(icons::FAST_TIER, false))
        .child(button(icons::PULL_REQUEST, false))
        .child(button(icons::SETTINGS_PLUGINS, false));
    let row = |title: &'static str, age: &'static str, selected: bool| {
        div()
            .flex_none()
            .h(k.px(24.0))
            .px(k.px(8.0))
            .rounded(k.px(6.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(k.px(8.0))
            .text_size(k.px(11.0))
            .when(selected, |d| d.bg(theme.accent_fill()))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(if selected {
                        theme.text_strong
                    } else {
                        theme.text
                    })
                    .child(title),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(k.px(10.0))
                    .text_color(theme.text_muted)
                    .child(age),
            )
    };
    let list = div()
        .flex_1()
        .min_w_0()
        .p(k.px(8.0))
        .flex()
        .flex_col()
        .gap(k.px(2.0))
        .child(
            div()
                .px(k.px(8.0))
                .pb(k.px(4.0))
                .text_size(k.px(10.0))
                .text_color(theme.text_muted)
                .child("Threads"),
        )
        .child(row("Fix login redirect", "now", true))
        .child(row("Weekly metrics report", "2h", false))
        .child(row("Add dark mode toggle", "1d", false))
        .child(row("Clean up old branches", "3d", false));
    let panel = scene_panel(theme, k, ICON_RAIL_WIDTH, 12.0)
        .flex_none()
        .h(k.px(ICON_RAIL_HEIGHT))
        .overflow_hidden()
        .child(rail)
        .child(list);
    div()
        .w(k.px(ICON_RAIL_WIDTH))
        .h_full()
        .pb(k.px(APPROVAL_MARGIN))
        .flex()
        .flex_col()
        .justify_end()
        .child(panel)
        .into_any_element()
}

/// The release's stage, or `None` when its notes name no scene: the scene
/// rising from the bottom edge of a grain field in the release's tint. `top_radius` and `bottom_radius` are the frame's rounding, which
/// the field's cells stay inside.
fn stage(
    release: &Release,
    height: f32,
    (top_radius, bottom_radius): (f32, f32),
    k: Scale,
    theme: &Theme,
    cx: &App,
) -> Option<gpui::Div> {
    let (scene, top) = match notes(release)?.scene.as_deref()? {
        "update-channel" => (update_channel_scene(theme, k, cx), Some(26.0)),
        "model-picker" => (model_picker_scene(theme, k), None),
        "computer-approval" => (
            computer_approval_scene(theme, approval_scale(k, height)),
            None,
        ),
        "machine-setup" => (
            machine_setup_scene(theme, fit_scale(k, height, SETUP_CARD_HEIGHT)),
            None,
        ),
        "image-build" => (
            image_build_scene(theme, fit_scale(k, height, IMAGE_BUILD_HEIGHT)),
            None,
        ),
        "cloud-desktop" => (
            cloud_desktop_scene(theme, fit_scale(k, height, DESKTOP_WINDOW_HEIGHT)),
            None,
        ),
        "pr-feedback" => (
            pr_feedback_scene(theme, fit_scale(k, height, FEEDBACK_PANEL_HEIGHT)),
            None,
        ),
        "steady-chat" => (
            steady_chat_scene(theme, fit_scale(k, height, STEADY_HEIGHT)),
            None,
        ),
        "fast-attachments" => (
            fast_attachments_scene(theme, fit_scale(k, height, FAST_HEIGHT)),
            None,
        ),
        "cloud-handoff" => (
            handoff_scene(theme, fit_scale(k, height, HANDOFF_HEIGHT)),
            None,
        ),
        "pr-status" => (
            pr_status_scene(theme, fit_scale(k, height, PR_STATUS_HEIGHT)),
            None,
        ),
        "chat-move" => (
            chat_move_scene(theme, fit_scale(k, height, MOVE_HEIGHT)),
            None,
        ),
        "team-workspaces" => (
            team_workspaces_scene(theme, fit_scale(k, height, TEAM_HEIGHT)),
            None,
        ),
        "computers-relay" => (
            computers_relay_scene(theme, fit_scale(k, height, RELAY_HEIGHT)),
            None,
        ),
        "computers-like-cloud" => (
            computers_like_cloud_scene(theme, fit_scale(k, height, LIKE_CLOUD_HEIGHT)),
            None,
        ),
        "local-logins" => (
            local_logins_scene(theme, fit_scale(k, height, LOCAL_LOGINS_HEIGHT)),
            None,
        ),
        "zuse-in-browser" => (
            zuse_in_browser_scene(theme, fit_scale(k, height, ZUSE_IN_BROWSER_HEIGHT)),
            None,
        ),
        "localhost-here" => (
            localhost_here_scene(theme, fit_scale(k, height, LOCALHOST_HERE_HEIGHT)),
            None,
        ),
        "short-drop" => (
            short_drop_scene(theme, fit_scale(k, height, SHORT_DROP_HEIGHT)),
            None,
        ),
        "switch-account" => (
            switch_account_scene(theme, fit_scale(k, height, SWITCH_ACCOUNT_HEIGHT)),
            None,
        ),
        "dictation" => (
            dictation_scene(theme, fit_scale(k, height, DICTATION_HEIGHT)),
            None,
        ),
        "slack-interns" => (
            slack_interns_scene(theme, fit_scale(k, height, SLACK_INTERNS_HEIGHT)),
            None,
        ),
        "intern-ready" => (
            intern_ready_scene(theme, fit_scale(k, height, INTERN_READY_HEIGHT)),
            None,
        ),
        "automation-created" => (
            automation_created_scene(theme, fit_scale(k, height, AUTOMATION_CREATED_HEIGHT)),
            None,
        ),
        "interns-and-credits" => (
            interns_and_credits_scene(theme, fit_scale(k, height, INTERNS_CREDITS_HEIGHT)),
            None,
        ),
        "cloud-interns" => (
            cloud_interns_scene(theme, fit_scale(k, height, CLOUD_INTERNS_HEIGHT)),
            None,
        ),
        "background-updates" => (
            background_updates_scene(theme, fit_scale(k, height, BACKGROUND_UPDATES_HEIGHT)),
            None,
        ),
        "running-turn" => (
            running_turn_scene(theme, fit_scale(k, height, RUNNING_TURN_HEIGHT)),
            None,
        ),
        "every-workspace" => (
            every_workspace_scene(theme, fit_scale(k, height, EVERY_WORKSPACE_HEIGHT)),
            None,
        ),
        "icon-rail" => (
            icon_rail_scene(theme, fit_scale(k, height, ICON_RAIL_HEIGHT)),
            None,
        ),
        _ => return None,
    };
    Some(
        div()
            .relative()
            .w_full()
            .h(px(height))
            .flex_none()
            .overflow_hidden()
            .child(announcement_background(
                theme,
                tint_ink(release, theme),
                top_radius,
                bottom_radius,
            ))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .top(k.px(top.unwrap_or(0.0)))
                    .flex()
                    .justify_center()
                    // Own layer: inside the frosted dialog the panels would
                    // otherwise share a draw order with the field.
                    .child(crate::frost::layered(scene)),
            ),
    )
}

/// The textured panel shared by release announcements and the skill installer.
pub(crate) fn announcement_background(
    theme: &Theme,
    ink: gpui::Hsla,
    top_radius: f32,
    bottom_radius: f32,
) -> gpui::Div {
    let tone = |sat: f32, lightness: f32| gpui::hsla(ink.h, (ink.s * sat).min(0.6), lightness, 1.0);
    // Grain reads as texture, not noise, when its tones sit close to the
    // base: a deep tinted gradient in the dark, a pale one in the light.
    let palette = if theme.appearance.is_dark() {
        FieldPalette {
            top: tone(0.78, 0.127),
            bottom: tone(0.8, 0.06),
            mid: tone(0.95, 0.19),
            high: tone(1.05, 0.29),
        }
    } else {
        FieldPalette {
            top: tone(1.15, 0.906),
            bottom: tone(1.1, 0.847),
            mid: tone(1.0, 0.804),
            high: tone(0.95, 0.657),
        }
    };
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .bottom_0()
        .rounded(px(top_radius))
        .bg(gpui::linear_gradient(
            180.0,
            gpui::linear_color_stop(palette.top, 0.0),
            gpui::linear_color_stop(palette.bottom, 1.0),
        ))
        .child(grain_field(palette, top_radius, bottom_radius))
}

/// One stage cell, in logical pixels: the send key's grain.
const FIELD_CELL: f32 = 2.0;
/// Densest the grain gets, in the frame's corners.
const FIELD_MAX_DENSITY: f32 = 0.62;

/// The stage's colours: a vertical base gradient and two grain tones.
#[derive(Clone, Copy)]
struct FieldPalette {
    top: gpui::Hsla,
    bottom: gpui::Hsla,
    mid: gpui::Hsla,
    high: gpui::Hsla,
}

/// Stable per-cell noise in `0..1`.
fn grain(x: u32, y: u32) -> f32 {
    let mut h = x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    (h ^ (h >> 16)) as f32 / u32::MAX as f32
}

/// How much grain stage cell `(nx, ny)` carries, with `nx` and `ny` in
/// `-1..1` from the centre: none behind the scene, thickening toward the
/// frame's edges.
fn field_density(nx: f32, ny: f32) -> f32 {
    let r = (nx * nx * 0.62 + ny * ny * 0.55).sqrt().min(1.0);
    let t = ((r - 0.3) / 0.7).clamp(0.0, 1.0);
    FIELD_MAX_DENSITY * t * t * (3.0 - 2.0 * t)
}

/// The tone cell `(x, y)` takes at `density`, if any: the deeper tone where
/// the grain is thickest, the mid tone around it.
fn field_tone(x: u32, y: u32, density: f32, palette: FieldPalette) -> Option<gpui::Hsla> {
    let n = grain(x, y);
    if n < density * density {
        Some(palette.high)
    } else if n < density {
        Some(palette.mid)
    } else {
        None
    }
}

/// The stage's grain: 2px cells of two close tones over the base gradient,
/// densest at the frame's edges. Paints its positioned parent, skipping cells
/// outside its rounded corners.
fn grain_field(palette: FieldPalette, top_radius: f32, bottom_radius: f32) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            if width < 1.0 || height < 1.0 {
                return;
            }
            let columns = (width / FIELD_CELL).round().max(1.0) as u32;
            let rows = (height / FIELD_CELL).round().max(1.0) as u32;
            let cell_w = width / columns as f32;
            let cell_h = height / rows as f32;
            for y in 0..rows {
                let cy = (y as f32 + 0.5) * cell_h;
                let (radius, dy) = if cy < height / 2.0 {
                    (top_radius, (top_radius - cy).max(0.0))
                } else {
                    (bottom_radius, (cy - (height - bottom_radius)).max(0.0))
                };
                for x in 0..columns {
                    let cx = (x as f32 + 0.5) * cell_w;
                    let dx = (radius - cx).max(cx - (width - radius)).max(0.0);
                    if dx * dx + dy * dy > radius * radius {
                        continue;
                    }
                    let density = field_density(cx / width * 2.0 - 1.0, cy / height * 2.0 - 1.0);
                    let Some(tone) = field_tone(x, y, density, palette) else {
                        continue;
                    };
                    window.paint_quad(gpui::fill(
                        gpui::Bounds::new(
                            bounds.origin
                                + gpui::point(px(x as f32 * cell_w), px(y as f32 * cell_h)),
                            gpui::size(px(cell_w), px(cell_h)),
                        ),
                        tone,
                    ));
                }
            }
        },
    )
    .absolute()
    .inset_0()
}

// ---------------------------------------------------------------------------
// Shell surfaces
// ---------------------------------------------------------------------------

impl Shell {
    /// Opens the dialog on the running release, or the newest one when the
    /// changelog doesn't list it (source builds ahead of a release).
    pub fn show_whats_new(&mut self, cx: &mut Context<Self>) {
        self.open_whats_new(current_index().unwrap_or(0), cx);
    }

    /// Opens the dialog on one bundled release (newest first); for fixtures.
    pub fn show_whats_new_at(&mut self, index: usize, cx: &mut Context<Self>) {
        self.open_whats_new(index, cx);
    }

    pub(super) fn open_whats_new(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < releases().len() {
            self.whats_new = Some(index);
            cx.notify();
        }
    }

    /// Hides the sidebar card until a newer release ships.
    fn mark_whats_new_seen(&mut self, cx: &mut Context<Self>) {
        let version = zuse_update::current_version().to_owned();
        if self.settings.whats_new_seen_version.as_deref() != Some(version.as_str()) {
            self.settings.whats_new_seen_version = Some(version);
            self.schedule_save(cx);
        }
        cx.notify();
    }

    /// The card above the sidebar footer while the running release's notes
    /// are unseen. Clicking it opens the dialog; the close button hides it.
    pub(super) fn render_whats_new_card(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let index = current_index()?;
        let release = &releases()[index];
        if self.settings.whats_new_seen_version.as_deref() == Some(release.version.as_str()) {
            return None;
        }
        let version = release.version.clone();
        let lead = notes(release)
            .map(|n| n.summary.clone())
            .or_else(|| release.highlights().into_iter().next().map(|h| h.title))
            .unwrap_or_default();
        let thumb = stage(
            release,
            CARD_THUMB_HEIGHT,
            (7.0, 7.0),
            Scale(COMPACT_SCALE),
            theme,
            cx,
        )
        .map(|s| {
            s.rounded(px(7.0))
                .border_1()
                .border_color(theme.hairline(0.08))
        });
        let has_thumb = thumb.is_some();
        let hover_bg = theme.glass_hover();
        let dismiss = div()
            .id("whats-new-card-dismiss")
            .absolute()
            .top(px(if has_thumb { 10.0 } else { 7.0 }))
            .right(px(if has_thumb { 10.0 } else { 7.0 }))
            .size(px(18.0))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .role(gpui::Role::Button)
            .aria_label(tr(cx, msg::native::whats_new_dismiss))
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.mark_whats_new_seen(cx);
            }))
            .tip(tr(cx, msg::native::whats_new_dismiss));
        // Over a scene the button needs its own plate; on the bare card it
        // is a quiet glyph like the sidebar's other controls.
        let dismiss = if has_thumb {
            dismiss
                .bg(gpui::black().opacity(0.45))
                .hover(|s| s.bg(gpui::black().opacity(0.75)))
                .child(icon(icons::CLOSE).size(px(9.0)).text_color(gpui::white()))
        } else {
            let wash = theme.ink(0.08);
            dismiss.hover(move |s| s.bg(wash)).child(
                icon(icons::CLOSE)
                    .size(px(9.0))
                    .text_color(theme.text_muted),
            )
        };
        Some(
            div()
                .id("whats-new-card")
                .relative()
                .mx(px(Theme::SPACE_SM))
                .mt(px(Theme::SPACE_XS))
                .mb(px(Theme::SPACE_XS))
                .p(px(5.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(theme.border)
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .role(gpui::Role::Button)
                .aria_label(tr(cx, |l| msg::native::whats_new_open(l, version.as_str())))
                .tip(tr(cx, |l| msg::native::whats_new_open(l, version.as_str())))
                .on_click(cx.listener(move |this, _, _, cx| this.open_whats_new(index, cx)))
                .children(thumb)
                .child(
                    div()
                        .px(px(4.0))
                        .pt(px(if has_thumb { 0.0 } else { 2.0 }))
                        .pb(px(2.0))
                        .when(!has_thumb, |s| s.pr(px(24.0)))
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            div()
                                .text_size(crate::typography::text_sm())
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(theme.text_strong)
                                .child(tr(cx, |l| {
                                    msg::native::whats_new_title(l, release.version.as_str())
                                })),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(crate::typography::text_xs())
                                .text_color(theme.text_muted)
                                .child(lead),
                        ),
                )
                .child(crate::frost::layered(dismiss))
                .into_any_element(),
        )
    }

    pub(super) fn render_whats_new_dialog(
        &mut self,
        viewport: gpui::Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let index = self.whats_new?;
        let all = releases();
        let release = all.get(index)?;
        let theme = Theme::of(cx).for_popup();
        let rows = rows(release);
        let total = release.highlights().len();
        let notes = notes(release);
        // Hand-written highlights summarise bullets, so count them as covered.
        let hidden = total.saturating_sub(rows.len());
        let older = all.get(index + 1).map(|r| r.version.clone());
        let newer = index.checked_sub(1);
        let version = release.version.clone();
        let title = tr(cx, |l| msg::native::whats_new_title(l, version.as_str()));
        let (width, scale) = dialog_layout(f32::from(viewport.width));

        let stage = stage(
            release,
            STAGE_HEIGHT * scale,
            (15.0, 0.0),
            Scale(scale),
            &theme,
            cx,
        )
        .map(|s| {
            s.rounded_t(px(15.0))
                .border_b_1()
                .border_color(theme.hairline(0.08))
        });
        let has_stage = stage.is_some();

        // Notes lead with their summary; bare releases use the version as the
        // headline and show change counts as metadata.
        let (meta, headline) = match notes {
            Some(notes) => (
                div()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(title.clone()),
                notes.summary.clone(),
            ),
            None => {
                let counts = release.counts();
                (
                    div().child(tr(cx, |l| {
                        msg::native::whats_new_summary(
                            l,
                            counts.added,
                            counts.changed,
                            counts.fixed,
                        )
                    })),
                    title.clone(),
                )
            }
        };
        let meta = div()
            .flex()
            .flex_wrap()
            .items_baseline()
            .justify_end()
            .gap_x(px(6.0))
            .text_size(crate::typography::text_xs())
            .text_color(theme.text_muted)
            .child(meta)
            .children(release.date.as_deref().map(|date| {
                div()
                    .flex()
                    .gap_x(px(6.0))
                    .child("·")
                    .child(release_date(date, cx))
            }));
        let headline = div()
            .flex_1()
            .min_w_0()
            .text_size(crate::typography::text_lg())
            .line_height(px(22.0))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(theme.text_strong)
            .child(headline);

        let list = div()
            .mt(px(18.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .children(rows.iter().map(|row| highlight_row(&theme, row)));

        let more = (hidden > 0).then(|| {
            let url = format!("{ALL_RELEASES_URL}#v{version}");
            let label = tr(cx, |l| msg::native::whats_new_more_plural(l, hidden));
            div()
                .id("whats-new-more")
                .mt(px(12.0))
                .ml(px(HIGHLIGHT_INDENT))
                .text_size(crate::typography::text_xs())
                .text_color(theme.text_muted)
                .cursor_pointer()
                .hover(|s| s.underline())
                .role(gpui::Role::Link)
                .aria_label(label.clone())
                .child(label)
                .on_click(move |_, _, cx| cx.open_url(&url))
        });

        let body = div()
            .id("whats-new-body")
            .flex_shrink(1.0)
            .min_h_0()
            .overflow_y_scroll()
            .children(stage)
            .child(
                div()
                    .px(px(INSET))
                    .pt(px(if has_stage { 16.0 } else { INSET }))
                    .pb(px(INSET))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(12.0))
                            .when(width < 360.0, |s| s.flex_col().gap(px(4.0)))
                            .child(headline)
                            .child(
                                meta.max_w(px(160.0))
                                    .when(width < 360.0, |s| s.max_w_full().w_full()),
                            ),
                    )
                    .child(list)
                    .children(more),
            );

        let footer =
            self.whats_new_footer(&theme, index, older, newer, width >= ROOMY_FOOTER_WIDTH, cx);
        let card = popover::dialog_card(&theme)
            .w(px(width))
            .p_0()
            .max_h((viewport.height - px(40.0)).max(px(0.0)))
            .child(body)
            .child(footer)
            .into_any_element();
        Some(popover::modal("whats-new-dialog", viewport, card))
    }

    /// The dialog's action band: this release's full notes and, with room,
    /// every release on the left; then paging through releases and the
    /// primary "Got it".
    fn whats_new_footer(
        &self,
        theme: &Theme,
        index: usize,
        older: Option<String>,
        newer: Option<usize>,
        roomy: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let muted = theme.text_muted;
        let strong = theme.text;
        let wash = theme.ink(0.06);
        let full_label = tr(cx, msg::native::whats_new_full_release);
        let full_url = format!("{ALL_RELEASES_URL}#v{}", releases()[index].version);
        let full_release = div()
            .id("whats-new-full-release")
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(12.0))
            .py(px(5.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border_strong)
            .text_size(crate::typography::text_sm())
            .text_color(strong)
            .cursor_pointer()
            .hover(move |s| s.bg(wash))
            .role(gpui::Role::Link)
            .aria_label(full_label.clone())
            .on_click(move |_, _, cx| cx.open_url(&full_url))
            .child(full_label)
            .child(icon(icons::ARROW_UP_RIGHT).size(px(11.0)).text_color(muted));
        let all_label = tr(cx, msg::native::whats_new_all_releases);
        let all_releases = div()
            .id("whats-new-all")
            .flex()
            .items_center()
            .gap(px(4.0))
            .py(px(5.0))
            .text_size(crate::typography::text_xs())
            .text_color(muted)
            .cursor_pointer()
            .hover(move |s| s.text_color(strong))
            .role(gpui::Role::Link)
            .aria_label(all_label.clone())
            .on_click(|_, _, cx| cx.open_url(ALL_RELEASES_URL))
            .child(all_label)
            .child(icon(icons::ARROW_UP_RIGHT).size(px(10.0)).text_color(muted));

        let previous = tr(cx, msg::native::whats_new_previous);
        let next = tr(cx, msg::native::whats_new_next);
        let older = older.map(|v| (SharedString::from(format!("{previous} · {v}")), index + 1));
        let newer = newer.map(|i| {
            let label = format!("{next} · {}", releases()[i].version);
            (SharedString::from(label), i)
        });
        let pager = div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .child(page_key(
                theme,
                "whats-new-older",
                icons::ALT_ARROW_LEFT,
                older,
                cx,
            ))
            .child(page_key(
                theme,
                "whats-new-newer",
                icons::ALT_ARROW_RIGHT,
                newer,
                cx,
            ));

        let got_it = popover::btn_primary(theme, &tr(cx, msg::native::whats_new_got_it))
            .id("whats-new-got-it")
            .px(px(14.0))
            .role(gpui::Role::Button)
            .on_click(cx.listener(|this, _, _, cx| {
                this.whats_new = None;
                this.mark_whats_new_seen(cx);
            }));

        popover::dialog_footer(theme)
            .m_0()
            .px(px(INSET))
            .py(px(10.0))
            .flex_none()
            .flex_wrap()
            .justify_between()
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(full_release)
                    // A narrow dialog keeps the release's own notes and
                    // drops the index link, so the keys stay on one line.
                    .when(roomy, |s| s.child(all_releases)),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(pager)
                    .child(got_it),
            )
    }
}

/// One pager key. `target` is its tooltip and the release it opens; at the
/// end of the list the key stays in place, dimmed, so the others don't shift.
fn page_key(
    theme: &Theme,
    id: &'static str,
    glyph: &'static str,
    target: Option<(SharedString, usize)>,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let base = div()
        .size(px(28.0))
        .rounded(px(7.0))
        .flex()
        .items_center()
        .justify_center();
    match target {
        Some((label, index)) => {
            let wash = theme.ink(0.07);
            base.id(id)
                .cursor_pointer()
                .hover(move |s| s.bg(wash))
                .role(gpui::Role::Button)
                .aria_label(label.clone())
                .tip(label)
                .on_click(cx.listener(move |this, _, _, cx| this.open_whats_new(index, cx)))
                .child(icon(glyph).size(px(13.0)).text_color(theme.text))
                .into_any_element()
        }
        None => base
            .opacity(0.35)
            .child(icon(glyph).size(px(13.0)).text_color(theme.text_muted))
            .into_any_element(),
    }
}

/// Icon column plus gap, so continuation lines align under the titles.
const HIGHLIGHT_INDENT: f32 = 25.0;
/// Highlight glyph size.
const HIGHLIGHT_ICON: f32 = 15.0;

/// One highlight: its glyph, then the title and description.
fn highlight_row(theme: &Theme, row: &Row) -> gpui::Div {
    // Body copy sits between primary and muted text: readable at length,
    // still a step below the titles.
    let body_color = if row.headline {
        mix(theme.text, theme.text_muted, 0.6)
    } else {
        theme.text_muted
    };
    div()
        .flex()
        .items_start()
        .gap(px(HIGHLIGHT_INDENT - HIGHLIGHT_ICON))
        .child(
            icon(row.icon)
                .flex_none()
                .size(px(HIGHLIGHT_ICON))
                .mt(px(2.0))
                .text_color(theme.text_muted),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .text_size(crate::typography::text_sm())
                .line_height(px(18.0))
                .child(
                    div()
                        .when(row.headline, |s| {
                            s.font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(theme.text_strong)
                        })
                        .when(!row.headline, |s| s.text_color(theme.text))
                        .child(row.title.clone()),
                )
                .children(row.body.clone().map(|body| {
                    div()
                        .text_size(crate::typography::text_xs())
                        .line_height(px(17.0))
                        .font_weight(gpui::FontWeight::NORMAL)
                        .text_color(body_color)
                        .child(body)
                })),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Scene names usable in `whats-new.json`; each needs an arm in [`stage`].
    const SCENES: [&str; 30] = [
        "update-channel",
        "model-picker",
        "computer-approval",
        "machine-setup",
        "image-build",
        "cloud-desktop",
        "pr-feedback",
        "steady-chat",
        "fast-attachments",
        "cloud-handoff",
        "pr-status",
        "chat-move",
        "team-workspaces",
        "computers-relay",
        "computers-like-cloud",
        "local-logins",
        "every-workspace",
        "running-turn",
        "background-updates",
        "cloud-interns",
        "interns-and-credits",
        "zuse-in-browser",
        "localhost-here",
        "short-drop",
        "switch-account",
        "dictation",
        "slack-interns",
        "intern-ready",
        "automation-created",
        "icon-rail",
    ];

    /// Release guard: the version being built and the newest changelog
    /// section must ship hand-written notes with a stage, so the dialog never
    /// opens on bare changelog bullets (see "Preparing a release" in
    /// `internal-docs/packaging.md`).
    #[test]
    fn the_release_being_built_has_whats_new_notes_with_a_scene() {
        let newest = releases().first().expect("CHANGELOG.md has a release");
        // This crate takes the workspace version from the root Cargo.toml.
        for version in [env!("CARGO_PKG_VERSION").to_owned(), newest.version.clone()] {
            let Some(n) = all_notes().get(&version) else {
                panic!("add a {version} entry to crates/ui/assets/whats-new.json");
            };
            assert!(!n.summary.trim().is_empty(), "{version}: empty summary");
            assert!(
                (2..=4).contains(&n.highlights.len()),
                "{version}: needs 2 to 4 highlights"
            );
            for h in &n.highlights {
                assert!(
                    named_icon(&h.icon).is_some(),
                    "{version}: unknown icon {}",
                    h.icon
                );
            }
            let scene = n.scene.as_deref().unwrap_or_default();
            assert!(
                SCENES.contains(&scene),
                "{version}: unknown scene {scene:?}"
            );
            if let Some(tint) = n.tint.as_deref() {
                assert!(TINTS.iter().any(|t| t.name == tint), "unknown tint {tint}");
            }
        }
    }

    #[test]
    fn pr_status_scene_fits_short_stages_and_its_width() {
        assert_eq!(fit_scale(Scale(1.0), STAGE_HEIGHT, PR_STATUS_HEIGHT).0, 1.0);
        let compact = fit_scale(Scale(COMPACT_SCALE), CARD_THUMB_HEIGHT, PR_STATUS_HEIGHT).0;
        assert!(
            (PR_STATUS_HEIGHT + APPROVAL_MARGIN) * compact <= CARD_THUMB_HEIGHT,
            "PR status scene overflows the sidebar thumbnail"
        );
        assert!(PR_STATUS_WIDTH <= STAGE_DESIGN_WIDTH);
    }

    #[test]
    fn chat_move_scene_fits_short_stages_and_its_width() {
        assert_eq!(fit_scale(Scale(1.0), STAGE_HEIGHT, MOVE_HEIGHT).0, 1.0);
        let compact = fit_scale(Scale(COMPACT_SCALE), CARD_THUMB_HEIGHT, MOVE_HEIGHT).0;
        assert!(
            (MOVE_HEIGHT + APPROVAL_MARGIN) * compact <= CARD_THUMB_HEIGHT,
            "chat move scene overflows the sidebar thumbnail"
        );
        assert!(MOVE_WIDTH <= STAGE_DESIGN_WIDTH);
        assert!(MOVE_CARD_WIDTH + HANDOFF_BASE_WIDTH < MOVE_WIDTH);
    }

    #[test]
    fn team_workspaces_scene_fits_short_stages_and_its_width() {
        assert_eq!(fit_scale(Scale(1.0), STAGE_HEIGHT, TEAM_HEIGHT).0, 1.0);
        let compact = fit_scale(Scale(COMPACT_SCALE), CARD_THUMB_HEIGHT, TEAM_HEIGHT).0;
        assert!(
            (TEAM_HEIGHT + APPROVAL_MARGIN) * compact <= CARD_THUMB_HEIGHT,
            "team workspaces scene overflows the sidebar thumbnail"
        );
        assert!(TEAM_WIDTH <= STAGE_DESIGN_WIDTH);
        assert!(TEAM_MEMBERS_WIDTH + TEAM_GAP + 2.0 * TEAM_PAD < TEAM_WIDTH);
        assert!(TEAM_SHARED_HEIGHT + 8.0 + 40.0 <= TEAM_CARD_HEIGHT);
    }

    #[test]
    fn localhost_here_scene_fits_short_stages_and_its_width() {
        let compact = fit_scale(
            Scale(COMPACT_SCALE),
            CARD_THUMB_HEIGHT,
            LOCALHOST_HERE_HEIGHT,
        );
        assert!(
            (LOCALHOST_HERE_HEIGHT + APPROVAL_MARGIN) * compact.0 <= CARD_THUMB_HEIGHT,
            "localhost scene overflows the sidebar thumbnail"
        );
        assert!(LOCALHOST_HERE_WIDTH <= STAGE_DESIGN_WIDTH);
        assert!(
            LOCALHOST_HERE_BAR_HEIGHT
                + LOCALHOST_HERE_PAGE_HEIGHT
                + LOCALHOST_HERE_ROW_HEIGHT * LOCALHOST_HERE_SERVERS.len() as f32
                + 10.0
                <= LOCALHOST_HERE_HEIGHT
        );
    }

    #[test]
    fn short_drop_scene_fits_short_stages_and_its_width() {
        let compact = fit_scale(Scale(COMPACT_SCALE), CARD_THUMB_HEIGHT, SHORT_DROP_HEIGHT);
        assert!((SHORT_DROP_HEIGHT + APPROVAL_MARGIN) * compact.0 <= CARD_THUMB_HEIGHT);
        assert!(SHORT_DROP_WIDTH <= STAGE_DESIGN_WIDTH);
        assert!(SHORT_DROP_ROW_HEIGHT * 3.0 + SHORT_DROP_PAD * 2.0 <= SHORT_DROP_HEIGHT);
    }

    #[test]
    fn switch_account_scene_fits_short_stages_and_its_width() {
        let compact = fit_scale(
            Scale(COMPACT_SCALE),
            CARD_THUMB_HEIGHT,
            SWITCH_ACCOUNT_HEIGHT,
        );
        assert!((SWITCH_ACCOUNT_HEIGHT + APPROVAL_MARGIN) * compact.0 <= CARD_THUMB_HEIGHT);
        assert!(SWITCH_ACCOUNT_WIDTH <= STAGE_DESIGN_WIDTH);
        assert!(
            SWITCH_ACCOUNT_ROW_HEIGHT * 3.0 + SWITCH_ACCOUNT_PAD * 2.0 <= SWITCH_ACCOUNT_HEIGHT
        );
    }

    #[test]
    fn dictation_scene_fits_short_stages_and_its_width() {
        let compact = fit_scale(Scale(COMPACT_SCALE), CARD_THUMB_HEIGHT, DICTATION_HEIGHT);
        assert!((DICTATION_HEIGHT + APPROVAL_MARGIN) * compact.0 <= CARD_THUMB_HEIGHT);
        assert!(DICTATION_WIDTH <= STAGE_DESIGN_WIDTH);
        assert!(
            DICTATION_TEXT_HEIGHT * 2.0 + DICTATION_FOOT_HEIGHT + DICTATION_PAD * 2.0
                <= DICTATION_HEIGHT
        );
        assert!(
            DICTATION_BARS
                .iter()
                .all(|bar| *bar <= DICTATION_FOOT_HEIGHT)
        );
    }

    #[test]
    fn computers_relay_scene_fits_short_stages_and_its_width() {
        assert_eq!(fit_scale(Scale(1.0), STAGE_HEIGHT, RELAY_HEIGHT).0, 1.0);
        let compact = fit_scale(Scale(COMPACT_SCALE), CARD_THUMB_HEIGHT, RELAY_HEIGHT).0;
        assert!(
            (RELAY_HEIGHT + APPROVAL_MARGIN) * compact <= CARD_THUMB_HEIGHT,
            "computers relay scene overflows the sidebar thumbnail"
        );
        assert!(RELAY_WIDTH <= STAGE_DESIGN_WIDTH);
        assert!(RELAY_SIDEBAR_WIDTH * 2.0 < RELAY_WIDTH);
        assert!(RELAY_SIDEBAR_CONTENT <= RELAY_HEIGHT);
    }

    #[test]
    fn computers_like_cloud_scene_fits_short_stages_and_its_width() {
        assert_eq!(
            fit_scale(Scale(1.0), STAGE_HEIGHT, LIKE_CLOUD_HEIGHT).0,
            1.0
        );
        let compact = fit_scale(Scale(COMPACT_SCALE), CARD_THUMB_HEIGHT, LIKE_CLOUD_HEIGHT).0;
        assert!(
            (LIKE_CLOUD_HEIGHT + APPROVAL_MARGIN) * compact <= CARD_THUMB_HEIGHT,
            "computers like cloud scene overflows the sidebar thumbnail"
        );
        assert!(LIKE_CLOUD_WIDTH <= STAGE_DESIGN_WIDTH);
        assert!(LIKE_CLOUD_TAB_WIDTH * LIKE_CLOUD_TABS as f32 <= LIKE_CLOUD_WIDTH);
        assert!(
            LIKE_CLOUD_TAB_HEIGHT
                + LIKE_CLOUD_HEADER_HEIGHT
                + LIKE_CLOUD_BODY_MIN
                + LIKE_CLOUD_COMPOSER_HEIGHT
                + 10.0
                <= LIKE_CLOUD_HEIGHT
        );
    }

    #[test]
    fn local_logins_scene_fits_short_stages_and_its_width() {
        assert_eq!(
            fit_scale(Scale(1.0), STAGE_HEIGHT, LOCAL_LOGINS_HEIGHT).0,
            1.0
        );
        let compact = fit_scale(Scale(COMPACT_SCALE), CARD_THUMB_HEIGHT, LOCAL_LOGINS_HEIGHT).0;
        assert!(
            (LOCAL_LOGINS_HEIGHT + APPROVAL_MARGIN) * compact <= CARD_THUMB_HEIGHT,
            "local logins scene overflows the sidebar thumbnail"
        );
        assert!(LOCAL_LOGINS_WIDTH <= STAGE_DESIGN_WIDTH);
        assert!(
            LOCAL_LOGINS_HEADER_HEIGHT
                + LOCAL_LOGINS_ROW_HEIGHT * LOCAL_LOGINS_ROWS as f32
                + LOCAL_LOGINS_FOOTER_HEIGHT
                + 10.0
                <= LOCAL_LOGINS_HEIGHT
        );
    }

    #[test]
    fn every_workspace_scene_fits_short_stages_and_its_width() {
        assert_eq!(
            fit_scale(Scale(1.0), STAGE_HEIGHT, EVERY_WORKSPACE_HEIGHT).0,
            1.0
        );
        let compact = fit_scale(
            Scale(COMPACT_SCALE),
            CARD_THUMB_HEIGHT,
            EVERY_WORKSPACE_HEIGHT,
        )
        .0;
        assert!(
            (EVERY_WORKSPACE_HEIGHT + APPROVAL_MARGIN) * compact <= CARD_THUMB_HEIGHT,
            "every workspace scene overflows the sidebar thumbnail"
        );
        assert!(EVERY_WORKSPACE_WIDTH <= STAGE_DESIGN_WIDTH);
        assert!(
            EVERY_WORKSPACE_HEADER_HEIGHT
                + EVERY_WORKSPACE_ROW_HEIGHT * EVERY_WORKSPACE_ROWS as f32
                + EVERY_WORKSPACE_FOOTER_HEIGHT
                + 10.0
                <= EVERY_WORKSPACE_HEIGHT
        );
    }

    #[test]
    fn running_turn_scene_fits_short_stages_and_its_width() {
        assert_eq!(
            fit_scale(Scale(1.0), STAGE_HEIGHT, RUNNING_TURN_HEIGHT).0,
            1.0
        );
        let compact = fit_scale(Scale(COMPACT_SCALE), CARD_THUMB_HEIGHT, RUNNING_TURN_HEIGHT).0;
        assert!((RUNNING_TURN_HEIGHT + APPROVAL_MARGIN) * compact <= CARD_THUMB_HEIGHT);
        assert!(RUNNING_TURN_WIDTH <= STAGE_DESIGN_WIDTH);
        assert!(
            RUNNING_TURN_HEADER_HEIGHT
                + RUNNING_TURN_MESSAGE_HEIGHT
                + RUNNING_TURN_STATUS_HEIGHT
                + 10.0
                <= RUNNING_TURN_HEIGHT
        );
    }

    #[test]
    fn background_updates_scene_fits_short_stages_and_its_width() {
        assert_eq!(
            fit_scale(Scale(1.0), STAGE_HEIGHT, BACKGROUND_UPDATES_HEIGHT).0,
            1.0
        );
        let compact = fit_scale(
            Scale(COMPACT_SCALE),
            CARD_THUMB_HEIGHT,
            BACKGROUND_UPDATES_HEIGHT,
        )
        .0;
        assert!((BACKGROUND_UPDATES_HEIGHT + APPROVAL_MARGIN) * compact <= CARD_THUMB_HEIGHT);
        assert!(BACKGROUND_UPDATES_WIDTH <= STAGE_DESIGN_WIDTH);
        assert!(
            BACKGROUND_UPDATES_HEADER_HEIGHT
                + BACKGROUND_UPDATES_MESSAGE_HEIGHT
                + BACKGROUND_UPDATES_STATUS_HEIGHT
                + 10.0
                <= BACKGROUND_UPDATES_HEIGHT
        );
    }

    #[test]
    fn cloud_interns_scene_fits_short_stages_and_its_width() {
        assert_eq!(
            fit_scale(Scale(1.0), STAGE_HEIGHT, CLOUD_INTERNS_HEIGHT).0,
            1.0
        );
        let compact = fit_scale(
            Scale(COMPACT_SCALE),
            CARD_THUMB_HEIGHT,
            CLOUD_INTERNS_HEIGHT,
        )
        .0;
        assert!((CLOUD_INTERNS_HEIGHT + APPROVAL_MARGIN) * compact <= CARD_THUMB_HEIGHT);
        assert!(CLOUD_INTERNS_WIDTH <= STAGE_DESIGN_WIDTH);
        assert!(
            CLOUD_INTERNS_HEADER_HEIGHT
                + CLOUD_INTERNS_RUN_ON_HEIGHT
                + CLOUD_INTERNS_WORKERS_HEIGHT
                + CLOUD_INTERNS_FOOTER_HEIGHT
                + 10.0
                <= CLOUD_INTERNS_HEIGHT
        );
    }

    #[test]
    fn interns_and_credits_scene_fits_short_stages_and_its_width() {
        assert_eq!(
            fit_scale(Scale(1.0), STAGE_HEIGHT, INTERNS_CREDITS_HEIGHT).0,
            1.0
        );
        let compact = fit_scale(
            Scale(COMPACT_SCALE),
            CARD_THUMB_HEIGHT,
            INTERNS_CREDITS_HEIGHT,
        )
        .0;
        assert!((INTERNS_CREDITS_HEIGHT + APPROVAL_MARGIN) * compact <= CARD_THUMB_HEIGHT);
        assert!(INTERNS_CREDITS_WIDTH <= STAGE_DESIGN_WIDTH);
        assert!(
            INTERNS_CREDITS_INTERN_HEIGHT + INTERNS_CREDITS_USAGE_HEIGHT + 10.0
                <= INTERNS_CREDITS_HEIGHT
        );
    }

    #[test]
    fn zuse_in_browser_scene_fits_short_stages_and_its_width() {
        assert_eq!(
            fit_scale(Scale(1.0), STAGE_HEIGHT, ZUSE_IN_BROWSER_HEIGHT).0,
            1.0
        );
        let compact = fit_scale(
            Scale(COMPACT_SCALE),
            CARD_THUMB_HEIGHT,
            ZUSE_IN_BROWSER_HEIGHT,
        )
        .0;
        assert!((ZUSE_IN_BROWSER_HEIGHT + APPROVAL_MARGIN) * compact <= CARD_THUMB_HEIGHT);
        assert!(ZUSE_IN_BROWSER_WIDTH <= STAGE_DESIGN_WIDTH);
        assert!(
            ZUSE_IN_BROWSER_BAR_HEIGHT
                + ZUSE_IN_BROWSER_ROW_HEIGHT * ZUSE_IN_BROWSER_STEPS.len() as f32
                + 10.0
                <= ZUSE_IN_BROWSER_HEIGHT
        );
    }

    #[test]
    fn slack_interns_scene_fits_short_stages_and_its_width() {
        assert_eq!(
            fit_scale(Scale(1.0), STAGE_HEIGHT, SLACK_INTERNS_HEIGHT).0,
            1.0
        );
        let compact = fit_scale(
            Scale(COMPACT_SCALE),
            CARD_THUMB_HEIGHT,
            SLACK_INTERNS_HEIGHT,
        )
        .0;
        assert!((SLACK_INTERNS_HEIGHT + APPROVAL_MARGIN) * compact <= CARD_THUMB_HEIGHT);
        assert!(SLACK_INTERNS_WIDTH <= STAGE_DESIGN_WIDTH);
        assert!(
            SLACK_INTERNS_HEADER_HEIGHT
                + SLACK_INTERNS_ASK_HEIGHT
                + SLACK_INTERNS_REPLY_HEIGHT
                + SLACK_INTERNS_STRIP_HEIGHT
                <= SLACK_INTERNS_HEIGHT
        );
    }

    #[test]
    fn intern_ready_scene_fits_short_stages_and_its_width() {
        assert_eq!(
            fit_scale(Scale(1.0), STAGE_HEIGHT, INTERN_READY_HEIGHT).0,
            1.0
        );
        let compact = fit_scale(Scale(COMPACT_SCALE), CARD_THUMB_HEIGHT, INTERN_READY_HEIGHT).0;
        assert!((INTERN_READY_HEIGHT + APPROVAL_MARGIN) * compact <= CARD_THUMB_HEIGHT);
        assert!(INTERN_READY_WIDTH <= STAGE_DESIGN_WIDTH);
        assert!(
            INTERN_READY_HEADER_HEIGHT + INTERN_READY_QUESTION_HEIGHT + INTERN_READY_STRIP_HEIGHT
                <= INTERN_READY_HEIGHT
        );
    }

    #[test]
    fn automation_created_scene_fits_short_stages_and_its_width() {
        assert_eq!(
            fit_scale(Scale(1.0), STAGE_HEIGHT, AUTOMATION_CREATED_HEIGHT).0,
            1.0
        );
        let compact = fit_scale(
            Scale(COMPACT_SCALE),
            CARD_THUMB_HEIGHT,
            AUTOMATION_CREATED_HEIGHT,
        )
        .0;
        assert!((AUTOMATION_CREATED_HEIGHT + APPROVAL_MARGIN) * compact <= CARD_THUMB_HEIGHT);
        assert!(AUTOMATION_CREATED_WIDTH <= STAGE_DESIGN_WIDTH);
        assert!(
            AUTOMATION_CREATED_HEADER_HEIGHT
                + AUTOMATION_CREATED_REPLY_HEIGHT
                + AUTOMATION_CREATED_ROW_HEIGHT
                <= AUTOMATION_CREATED_HEIGHT
        );
    }
}
