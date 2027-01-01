//! The composer's attached tray: one surface tucked behind the card's top
//! edge that stacks everything the next send depends on, in a fixed order —
//! no connection, staged annotations and attachments, provider sign-in, the
//! provider or send error, the agent's plan, and the queue. Each notice is a
//! [`TrayPill`] row (`min-h 32`, 12px text, a 16px icon slot); rows are
//! separated by hairlines, and the surface is the context tray's tonal tab
//! ([`super::context_tray_fill`], [`super::tray_inset`]) so the new-chat
//! selectors and these trays read as one object.
//!
//! The pure half (which error the tray shows, how it reads) is unit-tested
//! below; the rest renders on [`Composer`].

use crate::localization::message as tr;
use crate::tooltip::TooltipExt as _;
use std::collections::HashMap;
use std::time::Duration;
use zuse_i18n::messages as msg;

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FontWeight, Hsla, ObjectFit, SharedString,
    Subscription, Task, Window, div, img, prelude::*, px, relative,
};
use zuse_doc::{MessagePart, MessageRole, SessionMessageEntry};
use zuse_protocol::{AgentLoginMode, AgentLoginPoll, AgentLoginStart, AgentLoginStatus, HarnessId};
use zuse_rpc::methods;
use zuse_viewport::privacy::SensitiveText;

use super::{
    Composer, ComposerEvent, ComposerInput, ComposerInputEvent, WorkspaceCommand,
    composer_has_content,
};
use crate::icons::{self, icon};
use crate::theme::Theme;

/// `rounded-t-[1.2rem]`, the card's own radius.
pub(crate) const TRAY_RADIUS: f32 = super::COMPOSER_RADIUS;
const ROW_MIN_HEIGHT: f32 = 32.0;
const ROW_PAD_X: f32 = 12.0;
const TEXT_SIZE: f32 = 12.0;
const LINE_HEIGHT: f32 = 16.0;
const ICON_SLOT: f32 = 16.0;
/// The gap between a row's icon slot and its title.
const ICON_GAP: f32 = 8.0;
/// Where a row's title starts: a section opened below the row (an error's
/// full message) starts here too, under the title rather than the icon.
const ROW_TEXT_INSET: f32 = ROW_PAD_X + ICON_SLOT + ICON_GAP;
const GLYPH: f32 = 14.0;
pub(crate) const ICON_ACTION: f32 = 24.0;
const TEXT_ACTION_HEIGHT: f32 = 28.0;
const THUMB_RADIUS: f32 = 7.0;

pub(super) fn is_configuration_notice(
    message: &str,
    key: Option<&str>,
    notice: Option<&(String, String)>,
) -> bool {
    notice.is_some_and(|(chat, text)| key == Some(chat.as_str()) && message == text)
}
/// A send Cloud refused for the account's plan (its machine minutes, plan or
/// credit); the engine's text points to Settings → Billing.
fn opens_billing(message: &str) -> bool {
    message.contains("Settings → Billing")
}
/// `ContextPill` hover intent: open after a short dwell, close after a grace
/// that carries the pointer across the gap to the preview card.
const PREVIEW_OPEN_DELAY: Duration = Duration::from_millis(200);
const PREVIEW_CLOSE_GRACE: Duration = Duration::from_millis(140);
const LOGIN_POLL: Duration = Duration::from_millis(1500);

// ---------------------------------------------------------------------------
// Pure: which provider failure the tray shows, and how it reads
// ---------------------------------------------------------------------------

/// What kind of provider failure stopped the chat; picks the row's tone,
/// icon and recovery actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProviderErrorKind {
    UsageLimit,
    Reconnecting,
    SignIn,
    MissingWorkingDirectory,
    Generic,
}

pub(crate) fn interrupted_tool(message: &str) -> Option<&str> {
    message
        .trim()
        .strip_prefix("Tool ")?
        .strip_suffix(" has an unknown outcome. Inspect it before retrying.")
}

pub(crate) fn interrupted_intern_action(message: &str) -> bool {
    matches!(
        interrupted_tool(message),
        Some("zuse_intern_acknowledge" | "zuse_intern_command")
    )
}

/// Harnesses only report failures as text, so classify by the phrases they
/// use for limits, reconnects and lost credentials.
pub(crate) fn classify_provider_error(message: &str) -> ProviderErrorKind {
    if interrupted_tool(message).is_some() {
        return ProviderErrorKind::Generic;
    }
    let text = message.to_ascii_lowercase();
    let any = |needles: &[&str]| needles.iter().any(|needle| text.contains(needle));
    if any(&[
        "usage limit",
        "rate limit",
        "rate_limit",
        "ratelimit",
        "quota",
        "limit reached",
        "hit your limit",
        "too many requests",
        " 429",
        "429 ",
    ]) {
        ProviderErrorKind::UsageLimit
    } else if any(&[
        "not logged in",
        "not signed in",
        "please run /login",
        "please log in",
        "please sign in",
        "signed out",
        "log in again",
        "sign in again",
        "unauthorized",
        "unauthenticated",
        "authentication",
        "invalid api key",
        "invalid_api_key",
        "oauth token",
        " 401",
    ]) {
        ProviderErrorKind::SignIn
    } else if any(&["working directory not found", "working directory deleted"]) {
        ProviderErrorKind::MissingWorkingDirectory
    } else if any(&["reconnecting", "retrying"]) {
        ProviderErrorKind::Reconnecting
    } else {
        ProviderErrorKind::Generic
    }
}

/// The error that ended the chat's last turn: the last error part of the
/// final entry, when that entry is the agent's (a later prompt supersedes
/// it). Returns a stable id for dismissal and the full message.
pub(crate) fn latest_transcript_error(entries: &[SessionMessageEntry]) -> Option<(String, String)> {
    let last = entries.last()?;
    if last.role != MessageRole::Assistant {
        return None;
    }
    last.parts.iter().rev().find_map(|part| match part {
        MessagePart::Error { id, message } if !message.trim().is_empty() => Some((
            format!("{}#{id}", last.id),
            provider_error_message(last, message).trim().to_string(),
        )),
        _ => None,
    })
}

pub(crate) fn provider_error_message<'a>(entry: &SessionMessageEntry, message: &'a str) -> &'a str {
    if zuse_protocol::failure_class::FailureClass::classify(message)
        == zuse_protocol::failure_class::FailureClass::CliModelUnsupported
    {
        return "This model needs a newer Codex on this computer. Update Codex or choose another model.";
    }
    if message == "The agent refused to continue." && entry.parts.iter().any(|part| {
        matches!(part, MessagePart::Text { text, .. } if zuse_protocol::usage_limit::UsageLimitNotice::parse(text, entry.created_at).is_some())
    }) { "Limit reached" } else { message }
}

/// The prompt a Retry sends again: the text of the last user entry.
pub(crate) fn last_prompt_text(entries: &[SessionMessageEntry]) -> Option<String> {
    let entry = entries
        .iter()
        .rev()
        .find(|entry| entry.role == MessageRole::User)?;
    let text = entry
        .parts
        .iter()
        .filter_map(|part| match part {
            MessagePart::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    (!text.trim().is_empty()).then_some(text)
}

fn first_line(text: &str) -> SharedString {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_string()
        .into()
}

/// When a usage limit resets, without the date when that is today.
fn reset_time(at: chrono::DateTime<chrono::Local>, now: chrono::DateTime<chrono::Local>) -> String {
    let format = if at.date_naive() == now.date_naive() {
        "%-I:%M %p"
    } else {
        "%b %-d, %-I:%M %p"
    };
    at.format(format).to_string()
}

const CHECK_PROXY: &str = "Check CLIProxyAPI in Settings > Providers.";

fn proxy_error_copy(kind: ProviderErrorKind, message: &str) -> Option<(String, &'static str)> {
    if kind == ProviderErrorKind::SignIn {
        return Some(("CLIProxyAPI refused this chat".into(), CHECK_PROXY));
    }
    if let Some((reason, _)) = message.split_once(": CLIProxyAPI refused this chat.") {
        return Some((reason.into(), CHECK_PROXY));
    }
    if message.contains("CLIProxyAPI isn't answering") {
        return Some((
            "CLIProxyAPI isn't answering".into(),
            "Start it, or check it in Settings.",
        ));
    }
    message
        .contains("No CLIProxyAPI is set up")
        .then(|| ("CLIProxyAPI isn't set up".into(), "Add it in Settings."))
}

fn provider_error_copy(kind: ProviderErrorKind) -> &'static str {
    match kind {
        ProviderErrorKind::UsageLimit => "Limit reached",
        ProviderErrorKind::Reconnecting => "Reconnecting",
        ProviderErrorKind::SignIn => "Sign-in expired",
        ProviderErrorKind::MissingWorkingDirectory => "Directory deleted",
        ProviderErrorKind::Generic => "Run failed",
    }
}

// ---------------------------------------------------------------------------
// TrayPill: the shared row
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrayTone {
    Default,
    Warning,
    Accent,
    Danger,
}

impl TrayTone {
    fn icon(self, theme: &Theme) -> Hsla {
        match self {
            Self::Default => theme.text_muted,
            Self::Warning => theme.warning,
            Self::Accent => theme.accent,
            Self::Danger => theme.danger,
        }
    }

    fn title(self, theme: &Theme) -> Hsla {
        match self {
            Self::Warning => theme.warning_muted,
            _ => theme.text,
        }
    }
}

enum PillIcon {
    Glyph(&'static str),
    Element(AnyElement),
}

type PillClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
type PillKey = Box<dyn Fn(&gpui::KeyDownEvent, &mut Window, &mut App) + 'static>;

/// Height a notice's wrapped text is assumed to need on the first frame it
/// opens, before its real height has been measured.
const READABLE_GUESS: f32 = LINE_HEIGHT * 3.0;

/// Which tray notices are open to show their whole message, and how tall
/// each one's wrapped text measured last frame, so opening and closing ease
/// between one line and exactly that.
#[derive(Default)]
pub(crate) struct ReadableNotices {
    open: std::collections::HashSet<SharedString>,
    heights: std::rc::Rc<std::cell::RefCell<HashMap<SharedString, f32>>>,
}

impl ReadableNotices {
    pub(crate) fn is_open(&self, id: &str) -> bool {
        self.open.contains(id)
    }

    /// Open a closed notice, close an open one.
    pub(crate) fn toggle(&mut self, id: &SharedString) {
        if !self.open.remove(id) {
            self.open.insert(id.clone());
        }
    }

    /// Close `id`; false when it was not open.
    pub(crate) fn close(&mut self, id: &str) -> bool {
        self.open.remove(id)
    }

    /// Forget notices that are gone, so one that comes back starts closed.
    pub(crate) fn retain_shown(&mut self, shown: &[SharedString]) {
        self.open.retain(|id| shown.contains(id));
        self.heights.borrow_mut().retain(|id, _| shown.contains(id));
    }
}

/// How an expandable notice is drawn this frame.
pub(crate) struct Readable {
    /// 0 = one truncated line, 1 = fully open.
    progress: f32,
    open: bool,
    heights: std::rc::Rc<std::cell::RefCell<HashMap<SharedString, f32>>>,
    toggle: PillClick,
    key: PillKey,
}

impl Readable {
    pub(crate) fn new(
        progress: f32,
        open: bool,
        notices: &ReadableNotices,
        toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        key: impl Fn(&gpui::KeyDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            progress,
            open,
            heights: notices.heights.clone(),
            toggle: Box::new(toggle),
            key: Box::new(key),
        }
    }
}

/// The clipped height of an opening notice: one line eased toward the
/// measured height of its wrapped text. `None` once fully open, so text
/// that rewraps later is never cut off.
pub(crate) fn readable_height(progress: f32, natural: Option<f32>) -> Option<f32> {
    if progress >= 1.0 {
        return None;
    }
    let natural = natural.unwrap_or(READABLE_GUESS).max(LINE_HEIGHT);
    Some(LINE_HEIGHT + (natural - LINE_HEIGHT) * progress.clamp(0.0, 1.0))
}

/// One tray row (`TrayPill flush`): icon, medium title and a muted, truncated
/// subtitle, trailing actions, and an optional section expanded below a
/// hairline.
pub(crate) struct TrayPill {
    id: SharedString,
    icon: Option<PillIcon>,
    tone: TrayTone,
    title: SharedString,
    subtitle: Option<SharedString>,
    actions: Vec<AnyElement>,
    expanded: Option<AnyElement>,
    on_click: Option<(PillClick, SharedString)>,
    fill: Option<(Hsla, Hsla)>,
    readable: Option<Box<Readable>>,
    /// The whole explanation behind a short title: in the tooltip, and
    /// shown when the notice opens.
    detail: Option<SharedString>,
}

impl TrayPill {
    /// Its id, title and subtitle, for a test's failure message.
    #[cfg(test)]
    pub(crate) fn debug_text(&self) -> String {
        format!("{} {} {:?}", self.id, self.title, self.subtitle)
    }

    pub(crate) fn new(id: impl Into<SharedString>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon: None,
            tone: TrayTone::Default,
            title: title.into(),
            subtitle: None,
            actions: Vec::new(),
            expanded: None,
            on_click: None,
            fill: None,
            readable: None,
            detail: None,
        }
    }

    pub(crate) fn id(&self) -> &SharedString {
        &self.id
    }

    /// A one-line notice whose message may be cut off: it has no click of
    /// its own and no section below, so clicking it can open it instead.
    pub(crate) fn can_be_readable(&self) -> bool {
        self.on_click.is_none() && self.expanded.is_none()
    }

    /// The whole message, for the tooltip and screen readers.
    pub(crate) fn full_text(&self) -> SharedString {
        match self.subtitle.as_ref().or(self.detail.as_ref()) {
            Some(subtitle) => format!("{}: {subtitle}", self.title).into(),
            None => self.title.clone(),
        }
    }

    /// The whole explanation, kept out of the row until it opens.
    pub(crate) fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Clicking the message opens it to its whole text, wrapped; clicking
    /// again or Escape closes it.
    pub(crate) fn readable(mut self, readable: Readable) -> Self {
        self.readable = Some(Box::new(readable));
        self
    }

    pub(crate) fn glyph(mut self, path: &'static str) -> Self {
        self.icon = Some(PillIcon::Glyph(path));
        self
    }

    pub(crate) fn icon_element(mut self, element: impl IntoElement) -> Self {
        self.icon = Some(PillIcon::Element(element.into_any_element()));
        self
    }

    pub(crate) fn tone(mut self, tone: TrayTone) -> Self {
        self.tone = tone;
        self
    }

    pub(crate) fn subtitle(mut self, subtitle: impl Into<SharedString>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    pub(crate) fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }

    pub(crate) fn expanded(mut self, section: Option<AnyElement>) -> Self {
        self.expanded = section;
        self
    }

    /// The icon and titles become one button (expand a message, open a plan).
    pub(crate) fn on_click(
        mut self,
        aria: impl Into<SharedString>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some((Box::new(handler), aria.into()));
        self
    }

    /// A tinted row (the plan's `bg-primary/10 hover:bg-primary/15`).
    pub(crate) fn fill(mut self, rest: Hsla, hover: Hsla) -> Self {
        self.fill = Some((rest, hover));
        self
    }

    pub(crate) fn render(self, theme: &Theme, first: bool) -> AnyElement {
        let full_text = self.full_text();
        let tone = self.tone;
        let icon = self.icon.map(|glyph| {
            div()
                .size(px(ICON_SLOT))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(match glyph {
                    PillIcon::Glyph(path) => icon(path)
                        .size(px(GLYPH))
                        .text_color(tone.icon(theme))
                        .into_any_element(),
                    PillIcon::Element(element) => element,
                })
        });
        // Opening (or open): the text wraps inside a clip whose height eases
        // from one line to the wrapped text's measured height.
        let opening = self.readable.as_ref().filter(|r| r.progress > 0.0);
        let wrap = opening.is_some();
        let title = div()
            .debug_selector({
                let selector = format!("{}-title {}", self.id, self.title);
                move || selector
            })
            .flex_none()
            .max_w(relative(0.7))
            .when(!wrap, |el| el.truncate())
            .font_weight(FontWeight::MEDIUM)
            .text_color(tone.title(theme))
            .child(SensitiveText::new(self.title));
        let subtitle = self.subtitle.or(self.detail.filter(|_| wrap));
        let subtitle = subtitle.map(|subtitle| {
            div()
                .debug_selector({
                    let selector = format!("{}-subtitle {subtitle}", self.id);
                    move || selector
                })
                .flex_1()
                .min_w_0()
                .when(!wrap, |el| el.truncate())
                .text_color(theme.text_muted)
                .child(SensitiveText::new(subtitle))
        });
        let titles = match opening {
            None => div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(title)
                .children(subtitle)
                .into_any_element(),
            Some(readable) => {
                let id = self.id.clone();
                let heights = readable.heights.clone();
                let natural = heights.borrow().get(&id).copied();
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .when_some(readable_height(readable.progress, natural), |el, h| {
                        el.h(px(h))
                    })
                    .on_children_prepainted(move |bounds, _, _| {
                        if let Some(bounds) = bounds.first() {
                            heights
                                .borrow_mut()
                                .insert(id.clone(), f32::from(bounds.size.height));
                        }
                    })
                    .child(
                        div()
                            .w_full()
                            .flex_none()
                            .flex()
                            .items_start()
                            .gap(px(8.0))
                            .child(title)
                            .children(subtitle),
                    )
                    .into_any_element()
            }
        };
        let body = div()
            .id(SharedString::from(format!("{}-body", self.id)))
            .flex_1()
            .min_w_0()
            .flex()
            .when(wrap, |el| el.items_start())
            .when(!wrap, |el| el.items_center())
            // Wrapped, the first line sits where the single line did: level
            // with the 28px actions, 8px from the row's top and bottom.
            .when(wrap, |el| el.py(px(6.0)))
            .gap(px(ICON_GAP))
            .children(icon)
            .child(titles);
        let body = match (self.on_click, self.readable) {
            (Some((handler, aria)), _) => body
                .cursor_pointer()
                .role(gpui::Role::Button)
                .aria_label(aria)
                .on_click(handler),
            (None, Some(readable)) => {
                let readable = *readable;
                let key = readable.key;
                body.cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label(full_text.clone())
                    .aria_expanded(readable.open)
                    .tab_index(0)
                    .debug_selector({
                        let id = self.id.clone();
                        move || format!("{id}-body")
                    })
                    .on_click(readable.toggle)
                    .on_key_down(move |event, window, cx| key(event, window, cx))
                    // Open, the whole message is already on screen.
                    .when(!readable.open, |el| el.tip(full_text))
            }
            (None, None) => body,
        };
        let row = div()
            .min_h(px(ROW_MIN_HEIGHT))
            .min_w_0()
            .flex()
            // A wrapped message keeps its icon and actions on its first line.
            .when(wrap, |el| el.items_start())
            .when(!wrap, |el| el.items_center())
            .gap(px(8.0))
            .px(px(ROW_PAD_X))
            .py(px(if wrap { 2.0 } else { 4.0 }))
            .child(body)
            .when(!self.actions.is_empty(), |row| {
                row.child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .children(self.actions),
                )
            });
        div()
            .id(self.id)
            .w_full()
            .min_w_0()
            .text_size(px(TEXT_SIZE))
            .line_height(px(LINE_HEIGHT))
            .text_color(theme.text)
            // GPUI clips rectangularly: a tinted first row keeps the tray's
            // rounded corners itself.
            .when(first, |el| el.rounded_t(px(TRAY_RADIUS - 1.0)))
            .when_some(self.fill, |el, (rest, hover)| {
                el.bg(rest).hover(move |s| s.bg(hover))
            })
            .child(row)
            .when_some(self.expanded, |el, section| {
                el.child(
                    div()
                        .border_t_1()
                        .border_color(theme.border.opacity(0.4))
                        .child(section),
                )
            })
            .into_any_element()
    }
}

/// `trayPillActionClass`: a 24px muted icon button.
pub(crate) fn tray_icon_action(
    id: impl Into<gpui::ElementId>,
    glyph: &'static str,
    label: impl Into<SharedString>,
    size: f32,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let label = label.into();
    let hover = theme.element_hover;
    div()
        .id(id.into())
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .hover(move |s| s.bg(hover))
        .tip(label)
        .child(icon(glyph).size(px(GLYPH)).text_color(theme.text_muted))
}

/// `trayPillTextActionClass`: an `h-7 px-2` medium label (Sign in, Retry).
pub(crate) fn tray_text_action(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    glyph: Option<&'static str>,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let hover = theme.element_hover;
    div()
        .id(id.into())
        .h(px(TEXT_ACTION_HEIGHT))
        .flex_none()
        .px(px(8.0))
        .flex()
        .items_center()
        .gap(px(4.0))
        .rounded(px(6.0))
        .cursor_pointer()
        .role(gpui::Role::Button)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_strong)
        .hover(move |s| s.bg(hover))
        .children(glyph.map(|glyph| icon(glyph).size(px(GLYPH)).text_color(theme.text_muted)))
        .child(label.into())
}

/// A row's main action: a compact solid button, as tall as the row's
/// other small actions.
pub(crate) fn tray_primary_action(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let label: SharedString = label.into();
    crate::popover::solid_key(
        div()
            .id(id.into())
            .role(gpui::Role::Button)
            .aria_label(label.clone())
            .h(px(TEXT_ACTION_HEIGHT - 4.0))
            .flex_none()
            .px(px(10.0))
            .flex()
            .items_center()
            .rounded(px(6.0))
            .cursor_pointer()
            .font_weight(FontWeight::MEDIUM)
            .hover(|s| s.opacity(0.9)),
        theme,
        crate::popover::ActionTone::Primary,
        6.0,
    )
    .child(div().relative().child(label))
}

/// A secondary action beside [`tray_primary_action`]: muted text that
/// lifts on hover.
pub(crate) fn tray_quiet_action(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let label: SharedString = label.into();
    let (hover, text) = (theme.element_hover, theme.text);
    div()
        .id(id.into())
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .h(px(TEXT_ACTION_HEIGHT - 4.0))
        .flex_none()
        .px(px(8.0))
        .flex()
        .items_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_muted)
        .hover(move |s| s.bg(hover).text_color(text))
        .child(label)
}

/// A window opened on a sleeping cloud computer, before anything of it is
/// loaded. Never shown for a chat.
pub(crate) fn sleeping_computer_row(
    state: &Entity<crate::state::AppState>,
    cx: &App,
) -> Option<TrayPill> {
    let computer = state.read(cx);
    if !computer.computer_asleep() {
        return None;
    }
    let theme = Theme::of(cx);
    let action = if computer.connecting_now() {
        div()
            .px(px(8.0))
            .text_color(theme.text_muted)
            .child("Waking…")
            .into_any_element()
    } else {
        let target = state.downgrade();
        tray_text_action("tray-computer-asleep-wake", "Wake", None, theme)
            .debug_selector(|| "tray-computer-asleep-wake".into())
            .on_click(move |_, _, cx| {
                if let Some(target) = target.upgrade() {
                    crate::state::AppState::wake_computer(target, cx)
                }
            })
            .into_any_element()
    };
    let mut pill = TrayPill::new("tray-computer-asleep", "Sleeping")
        .glyph(icons::MOON)
        .action(action);
    if let Some(error) = computer.computer_wake_error() {
        pill = pill.subtitle(error.to_owned());
    }
    Some(pill)
}

/// An offline cloud computer whose chat's saved history could not be read:
/// the reason, and Try again (the same loader, `AppState::read_saved_history`).
/// Never a blank chat.
pub(crate) fn saved_history_failed_row(
    state: &Entity<crate::state::AppState>,
    cx: &App,
) -> Option<TrayPill> {
    let error = state.read(cx).saved_history_error()?;
    let theme = Theme::of(cx);
    let target = state.downgrade();
    let action = tray_text_action("tray-saved-history-retry", "Try again", None, theme)
        .debug_selector(|| "tray-saved-history-retry".into())
        .on_click(move |_, _, cx| {
            if let Some(target) = target.upgrade() {
                crate::state::AppState::retry_saved_history(target, cx)
            }
        })
        .into_any_element();
    Some(
        TrayPill::new("tray-saved-history-failed", "Couldn't load this chat")
            .glyph(icons::MOON)
            .subtitle(error.to_owned())
            .action(action),
    )
}

/// The tray surface: the context tray's tonal fill and a faint hairline
/// with rounded top corners. The card overlaps its lower edge, so it pads
/// that strip clear. While a drag is in flight it stops occluding so drops
/// reach the conversation's drop zone beneath.
pub(crate) fn tray_surface(theme: &Theme, dragging: bool) -> gpui::Div {
    div()
        .when(!dragging, |el| el.occlude())
        .rounded_t(px(TRAY_RADIUS))
        .bg(super::context_tray_fill(theme))
        .border_1()
        .border_color(theme.hairline(0.06))
        .pb(px(super::QUEUE_COMPOSER_OVERLAP))
        .flex()
        .flex_col()
}

/// A row in the stack, before hairlines and corner rounding are applied.
pub(crate) enum TrayRow {
    Pill(TrayPill),
    Element(AnyElement),
}

/// The in-card drop target (`inset-1 rounded-lg border-dashed bg-popover`):
/// shown while a workspace path is dragged over the card.
pub(crate) fn drop_overlay(
    theme: &Theme,
    side_chat: bool,
    cx: &gpui::App,
) -> gpui::Stateful<gpui::Div> {
    let theme = theme.for_popup();
    div()
        .id("composer-drop-overlay")
        .absolute()
        .top(px(-30.0))
        .left_0()
        .right_0()
        .bottom_0()
        .child(
            div()
                .absolute()
                .top(px(32.0))
                .left(px(2.0))
                .right(px(2.0))
                .bottom(px(2.0))
                .rounded(px(super::COMPOSER_RADIUS - 2.0))
                .border_1()
                .border_dashed()
                .border_color(theme.accent)
                .opacity(0.0)
                .drag_over::<crate::files::WorkspacePathDrag>(|style, _, _, _| style.opacity(1.0)),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(26.0))
                .debug_selector(|| "composer-drop-hint".into())
                .flex()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .opacity(0.0)
                .drag_over::<crate::files::WorkspacePathDrag>(|style, _, _, _| style.opacity(1.0))
                .when(!side_chat, |hint| {
                    hint.group_drag_over::<gpui::ExternalPaths>("window-attachment-drop", |style| {
                        style.opacity(1.0)
                    })
                })
                .child(
                    icon(icons::UPLOAD)
                        .size(px(14.0))
                        .text_color(theme.text_muted),
                )
                .child(tr(cx, msg::chat::chat_composer_drop_files_to_attach)),
        )
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

/// Tray presentation state on the composer.
#[derive(Default)]
pub(crate) struct TrayState {
    /// The full error message whose details are expanded (a new failure
    /// always starts collapsed).
    expanded_error: Option<String>,
    /// Per chat: the transcript error the user dismissed.
    dismissed_errors: HashMap<String, String>,
    /// Auth failures whose sign-in landed while their chat wasn't open here
    /// to pick back up: they offer Retry instead of another sign-in.
    signed_in_errors: std::collections::HashSet<String>,
    annotations: AnnotationPreview,
    login: Option<TrayLogin>,
    login_attempts: u64,
    usage_recovery: Option<UsageRecovery>,
    directory_check: Option<DirectoryCheck>,
    /// Chats whose Background work row is expanded.
    pub(super) background_open: std::collections::HashSet<String>,
    /// Background processes with a stop request on its way.
    pub(super) background_stops: std::collections::HashSet<String>,
    /// The working threads of the Intern whose coordinator is in front
    /// (see `Composer::set_intern_threads`).
    pub(super) intern_threads: Option<super::background_tray::InternThreads>,
    /// 1-second refresh task while an active thread goal shows a live timer.
    goal_tick: Option<Task<()>>,
}

#[derive(Default, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageResumeStatus {
    pending: Option<UsagePending>,
}
#[derive(PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsagePending {
    resets_at: Option<i64>,
    enabled: bool,
}
struct UsageRecovery {
    key: String,
    target: Option<String>,
    engine: crate::state::EngineHandle,
    status: UsageResumeStatus,
    busy: bool,
    revision: u64,
    error: Option<String>,
    _task: Task<()>,
}

#[derive(Default, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatDirectoryStatus {
    exists: bool,
    cwd: Option<String>,
    restorable: bool,
}

struct DirectoryCheck {
    chat: String,
    cwd: String,
    status: Option<ChatDirectoryStatus>,
    restoring: bool,
    error: Option<String>,
    _task: Option<Task<()>>,
}

#[derive(Default)]
struct AnnotationPreview {
    open: bool,
    /// Opened by a click: stays up after the pointer leaves.
    pinned: bool,
    trigger_hovered: bool,
    card_hovered: bool,
    task: Option<Task<()>>,
    editing: Option<AnnotationEdit>,
}

struct AnnotationEdit {
    id: String,
    input: Entity<ComposerInput>,
    _submit: Subscription,
}

enum LoginStep {
    Starting,
    Waiting {
        message: Option<String>,
    },
    PasteCode {
        submitting: bool,
        error: Option<String>,
    },
    Failed(String),
}

/// A provider sign-in completed in the tray, through a browser or pasted code.
struct TrayLogin {
    chat: String,
    error_id: Option<String>,
    target: Option<String>,
    attempt: u64,
    login_id: Option<String>,
    url: Option<String>,
    step: LoginStep,
    code_input: Option<Entity<ComposerInput>>,
    _code_events: Option<Subscription>,
    _task: Option<Task<()>>,
}

fn login_params(target: &Option<String>, mut value: serde_json::Value) -> serde_json::Value {
    if let (Some(target), Some(object)) = (target, value.as_object_mut()) {
        object.insert("targetDeviceId".into(), serde_json::json!(target));
    }
    value
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

fn goal_elapsed_seconds(goal: &zuse_protocol::ThreadGoal, now_ms: i64) -> Option<i64> {
    if goal.status == "active"
        && let Some(started) = goal.started_at
    {
        return Some(now_ms.saturating_sub(started).max(0) / 1000);
    }
    goal.time_used_seconds.map(|secs| secs as i64)
}

/// "Paused · 2m 5s": why the goal is not moving, and how long it ran.
fn goal_meta_label(goal: &zuse_protocol::ThreadGoal, now_ms: i64) -> Option<String> {
    let state = match goal.status.as_str() {
        "paused" => Some("Paused"),
        "blocked" => Some("Blocked"),
        "usageLimited" => Some("Usage limit"),
        "budgetLimited" => Some("Budget limit"),
        _ => None,
    };
    let elapsed = goal_elapsed_seconds(goal, now_ms).map(crate::transcript::format_elapsed);
    let parts: Vec<String> = state
        .map(str::to_owned)
        .into_iter()
        .chain(elapsed)
        .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn goal_pill(goal: &zuse_protocol::ThreadGoal) -> Option<TrayPill> {
    // The row is one line of plain text, so code ticks and line breaks go.
    let objective = zuse_protocol::view::single_line(&goal.objective.replace('`', ""));
    if objective.is_empty() {
        return None;
    }
    // Pausing is the person's own choice, not a problem to flag.
    let tone = match goal.status.as_str() {
        "complete" => return None,
        "blocked" | "usageLimited" | "budgetLimited" => TrayTone::Warning,
        _ => TrayTone::Default,
    };
    Some(
        TrayPill::new("tray-thread-goal", "Goal")
            .tone(tone)
            .glyph(icons::FLAG)
            .subtitle(objective),
    )
}

pub(super) fn send_failure_detail(mut message: &str) -> &str {
    while let Some(detail) = message.strip_prefix("Couldn't send:") {
        message = detail.trim_start();
    }
    // What went wrong underneath is for the open row and its copy button.
    message.lines().next().unwrap_or_default()
}

impl Composer {
    /// The attached tray stack, or `None` when nothing needs showing.
    /// `embedded`: the rows go inside the new-chat selector tray (which owns
    /// the surface) above its chips; otherwise they get their own surface
    /// tucked behind the card.
    pub(crate) fn render_tray_stack(
        &mut self,
        show_queue_latest_shortcut: bool,
        embedded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).clone();
        let mut rows = Vec::new();
        // The prompt itself is already in the transcript; the tray only says
        // what the cloud computer is doing.
        if let Some(row) = self.cloud_status_row(&theme, cx) {
            rows.push(TrayRow::Pill(row));
            if self.cloud_launch_pending(cx) {
                // Nothing else in the tray while the launch owns it.
            } else if let Some(notice) = self.cloud_model_notice_row(&theme, cx) {
                rows.push(TrayRow::Pill(notice));
            }
        } else if let Some(notice) = self.cloud_model_notice_row(&theme, cx) {
            rows.push(TrayRow::Pill(notice));
        }
        rows.extend(self.cloud_outcome_row(&theme, cx).map(TrayRow::Pill));
        rows.extend(self.cloud_read_refused_row(&theme).map(TrayRow::Pill));
        rows.extend(self.cloud_held_row(&theme, cx).map(TrayRow::Pill));
        rows.extend(self.cloud_uploading_row().map(TrayRow::Pill));
        rows.extend(self.cloud_waiting_row().map(TrayRow::Pill));
        rows.extend(self.cloud_runtime_update_row(&theme, cx).map(TrayRow::Pill));
        rows.extend(self.live_cloud_row(&theme, cx).map(TrayRow::Pill));
        rows.extend(
            self.computer_tray_rows(&theme, cx)
                .into_iter()
                .map(TrayRow::Pill),
        );
        rows.extend(self.held_send_row(&theme, cx).map(TrayRow::Pill));
        rows.extend(self.connection_row(cx).map(TrayRow::Pill));
        rows.extend(self.attachment_limit_row(cx).map(TrayRow::Pill));
        rows.extend(self.rewind_row(&theme, cx).map(TrayRow::Pill));
        rows.extend(self.project_creation_row(&theme, cx).map(TrayRow::Pill));
        rows.extend(
            self.attachment_row(&theme, window, cx)
                .map(TrayRow::Element),
        );
        rows.extend(self.directory_deleted_row(&theme, cx).map(TrayRow::Pill));
        let (sign_in, error) = self.provider_rows(&theme, cx);
        rows.extend(sign_in.map(TrayRow::Pill));
        rows.extend(error.map(TrayRow::Pill));
        rows.extend(self.background_work_pill(cx).map(TrayRow::Pill));
        rows.extend(self.goal_row(&theme, cx).map(TrayRow::Pill));
        rows.extend(self.todo_tray_pill(window, cx).map(TrayRow::Pill));
        rows.extend(
            self.render_queue_panel(show_queue_latest_shortcut, window, cx)
                .map(TrayRow::Element),
        );
        let rows = self.make_notices_readable(rows, window, cx);
        if rows.is_empty() {
            return None;
        }
        let hairline = theme.border.opacity(0.35);
        let rows = rows.into_iter().enumerate().map(|(ix, row)| {
            let row = match row {
                TrayRow::Pill(pill) => pill.render(&theme, ix == 0),
                TrayRow::Element(element) => element,
            };
            div()
                .w_full()
                .min_w_0()
                .when(ix > 0, |el| el.border_t_1().border_color(hairline))
                .child(row)
                .into_any_element()
        });
        if embedded {
            return Some(
                div()
                    .debug_selector(|| "composer-tray".into())
                    .flex()
                    .flex_col()
                    .border_b_1()
                    .border_color(hairline)
                    .children(rows)
                    .into_any_element(),
            );
        }
        let surface = tray_surface(&theme, cx.has_active_drag())
            .debug_selector(|| "composer-tray".into())
            .children(rows);
        Some(
            crate::frost::frosted(TRAY_RADIUS, crate::frost::MENU_BLUR, surface).into_any_element(),
        )
    }

    /// Every one-line notice can be opened to read its whole message: a click
    /// (or Enter/Space) eases it open with the text wrapped, and a second
    /// click or Escape closes it. Closed, its tooltip carries the full text.
    fn make_notices_readable(
        &mut self,
        rows: Vec<TrayRow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<TrayRow> {
        let shown: Vec<SharedString> = rows
            .iter()
            .filter_map(|row| match row {
                TrayRow::Pill(pill) if pill.can_be_readable() => Some(pill.id().clone()),
                _ => None,
            })
            .collect();
        self.readable_notices.retain_shown(&shown);
        let reduced = crate::motion::reduced_motion(cx);
        let view = cx.entity_id();
        rows.into_iter()
            .map(|row| match row {
                TrayRow::Pill(pill) if pill.can_be_readable() => {
                    let id = pill.id().clone();
                    let open = self.readable_notices.is_open(&id);
                    let progress = crate::motion::state_t(
                        &format!("tray-notice-{view}-{id}"),
                        open,
                        crate::motion::COLLAPSE,
                        reduced,
                    );
                    // Includes the first frame after a flip, which still
                    // reads its starting value.
                    if progress != if open { 1.0 } else { 0.0 } {
                        window.request_animation_frame();
                    }
                    let toggle = {
                        let id = id.clone();
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.readable_notices.toggle(&id);
                            cx.notify();
                        })
                    };
                    let key = cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                        if event.keystroke.key == "escape" && this.readable_notices.close(&id) {
                            cx.stop_propagation();
                            cx.notify();
                        }
                    });
                    TrayRow::Pill(pill.readable(Readable::new(
                        progress,
                        open,
                        &self.readable_notices,
                        toggle,
                        key,
                    )))
                }
                row => row,
            })
            .collect()
    }

    fn goal_row(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<TrayPill> {
        let goal = self.state.read(cx).thread_goal.clone();
        let live_timer = goal
            .as_ref()
            .is_some_and(|g| g.status == "active" && g.started_at.is_some());
        if live_timer {
            if self.tray.goal_tick.is_none() {
                self.tray.goal_tick = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(std::time::Duration::from_secs(1))
                            .await;
                        let keep = this
                            .update(cx, |this, cx| {
                                let active =
                                    this.state.read(cx).thread_goal.as_ref().is_some_and(|g| {
                                        g.status == "active" && g.started_at.is_some()
                                    });
                                if active {
                                    cx.notify();
                                } else {
                                    this.tray.goal_tick = None;
                                }
                                active
                            })
                            .unwrap_or(false);
                        if !keep {
                            break;
                        }
                    }
                }));
            }
        } else {
            self.tray.goal_tick = None;
        }
        let goal = goal?;
        let mut pill = goal_pill(&goal)?;
        let now_ms = chrono::Utc::now().timestamp_millis();
        if let Some(meta) = goal_meta_label(&goal, now_ms) {
            pill = pill.action(
                div()
                    .pr(px(6.0))
                    .font_features(crate::typography::tabular())
                    .text_color(theme.text_muted)
                    .child(meta)
                    .into_any_element(),
            );
        }
        let running = self.run_live(cx);
        let interrupting = self
            .state
            .read(cx)
            .selected_chat
            .as_deref()
            .is_some_and(|chat_id| self.is_interrupting(chat_id, cx));
        if running && goal.status == "active" {
            pill = pill.action(
                tray_icon_action(
                    "tray-thread-goal-pause",
                    icons::PAUSE,
                    "Pause goal",
                    TEXT_ACTION_HEIGHT,
                    theme,
                )
                .when(!interrupting, |el| {
                    el.on_click(cx.listener(|this, _, _, cx| {
                        this.interrupt_selected(cx);
                    }))
                })
                .into_any_element(),
            );
        } else if !running {
            pill = pill.action(
                tray_icon_action(
                    "tray-thread-goal-resume",
                    icons::ACTION_PLAY,
                    "Resume goal",
                    TEXT_ACTION_HEIGHT,
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.send_beside_draft("Continue working on the goal.".into(), false, cx);
                }))
                .into_any_element(),
            );
        }
        pill = pill.action(
            tray_icon_action(
                "tray-thread-goal-end",
                icons::CLOSE,
                "End goal",
                TEXT_ACTION_HEIGHT,
                theme,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.send_beside_draft("Stop and cancel the current /goal.".into(), true, cx);
            }))
            .into_any_element(),
        );
        Some(pill)
    }

    fn cloud_model_notice_row(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<TrayPill> {
        let (message, retry) = self.pickers.read(cx).cloud_model_notice(cx)?;
        let row = TrayPill::new("native-cloud-models", message).glyph(crate::icons::CLOUD);
        Some(if retry {
            row.action(
                tray_text_action("retry-cloud-models", "Retry", None, theme).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.pickers
                            .update(cx, |picker, cx| picker.refresh_cloud_models(cx));
                    },
                )),
            )
        } else {
            row
        })
    }

    /// A quiet note while a cloud draft holds just what fit after files were
    /// left out at its limit; it goes once the draft's files change.
    pub(super) fn attachment_limit_row(&self, cx: &App) -> Option<TrayPill> {
        let (key, note, count) = self.attachment_limit_note.as_ref()?;
        if *key != self.current_key || *count != self.staged().len() {
            return None;
        }
        let limit = self.cloud_attachment_limit(cx)?;
        Some(
            TrayPill::new("cloud-attachment-limit", note.clone())
                .glyph(icons::PAPERCLIP)
                .subtitle(format!(
                    "A cloud message takes up to {} files, 200 MB together.",
                    limit.files
                )),
        )
    }

    /// A message held for a person's own computer that is offline, or
    /// for a thread still being restored: it sends when that is back, and
    /// Cancel leaves it as a draft. A cloud computer that is away never holds
    /// one ([`Self::refuse`]).
    pub(in crate::composer) fn held_send_row(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<TrayPill> {
        self.pending_held_send(cx)?;
        let state = self.state.read(cx);
        let (note, glyph) = if !state.computer_offline() && state.chat_restoring(&self.current_key)
        {
            (RESTORING_NOTE.to_owned(), icons::REFRESH)
        } else {
            (
                held_send_note(&offline_computer_name(state)),
                icons::WIFI_OFF,
            )
        };
        Some(
            TrayPill::new("tray-held-send", note).glyph(glyph).action(
                tray_text_action("tray-held-send-cancel", "Cancel", None, theme)
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_held_send(cx))),
            ),
        )
    }

    /// "No connection" while offline; a quiet reconnecting row while only the
    /// selected target's delivery path is degraded (sends will queue).
    pub(crate) fn connection_row(&self, cx: &App) -> Option<TrayPill> {
        use zuse_protocol::ConnectivityState as S;
        let state = self.state.read(cx);
        if state.connectivity.state == S::Offline {
            return Some(
                TrayPill::new("tray-no-connection", "No connection")
                    .glyph(icons::WIFI_OFF)
                    .subtitle("Cloud and remote computers reconnect when you're back online."),
            );
        }
        // A cloud chat says its computer can't be reached in its own strip
        // above the composer, with Reconnect. A second offline row here
        // would only repeat it.
        if self.native_cloud_target().is_some() {
            return None;
        }
        // A cloud computer (a cloud Intern's) says nothing about itself
        // here, as a local chat says nothing about its engine: asleep,
        // waking, starting or reconnecting, its chat reads from what it has
        // and a message sent meanwhile shows in the chat with the working
        // line until the computer takes it. A wake that failed is that
        // message's failure: its line says why, with the code, the
        // message's reference and Retry (`AppState::send_failure_reason`).
        if let Some(row) = saved_history_failed_row(&self.state, cx) {
            return Some(row);
        }
        if state.cloud_computer_coming_up() || state.cloud_wake_failed() {
            return None;
        }
        if state.remote_computer_connecting() {
            return Some(
                TrayPill::new("tray-device-connecting", "Connecting…")
                    .glyph(icons::WIFI_OFF)
                    .subtitle(offline_computer_name(state)),
            );
        }
        // A remote computer this workspace can't reach: its cached chats stay
        // readable, it is tried again on its own (`AppState::retry_boot_later`)
        // and Retry tries it now.
        // A held message's row already says the computer is away.
        if state.computer_offline() && self.pending_held_send(cx).is_some() {
            return None;
        }
        if state.computer_offline() {
            let theme = Theme::of(cx);
            let action = if state.connecting_now() {
                div()
                    .px(px(8.0))
                    .text_color(theme.text_muted)
                    .child("Connecting…")
                    .into_any_element()
            } else {
                // Weak: a built row can outlive its frame (elements live in
                // an arena until the next draw), and must not keep the
                // computer's state alive.
                let target = self.state.downgrade();
                tray_text_action("tray-device-offline-retry", "Retry", None, theme)
                    .debug_selector(|| "tray-device-offline-retry".into())
                    .on_click(move |_, _, cx| {
                        if let Some(target) = target.upgrade() {
                            crate::state::AppState::retry_computer(target, cx)
                        }
                    })
                    .into_any_element()
            };
            let pill = match state.computer_refusal() {
                Some(reason) => TrayPill::new("tray-device-offline", "Couldn't connect")
                    .subtitle(reason.to_owned()),
                None if state
                    .engine()
                    .and_then(|engine| engine.cloud_target())
                    .is_some() =>
                {
                    TrayPill::new("tray-device-offline", "Catching up…")
                        .subtitle(crate::computers::run_on::KEEPS_DRAFT)
                }
                None => TrayPill::new(
                    "tray-device-offline",
                    crate::computers::run_on::offline_note(&offline_computer_name(state)),
                )
                .subtitle(crate::computers::run_on::KEEPS_DRAFT),
            };
            return Some(pill.glyph(icons::WIFI_OFF).action(action));
        }
        let now = chrono::Utc::now();
        if state
            .selected_chat
            .as_deref()
            .is_some_and(|id| state.chat_device_offline(id, now))
        {
            return Some(
                TrayPill::new("tray-device-offline", "Device offline").glyph(icons::WIFI_OFF),
            );
        }
        let degraded = match state.selected_chat.as_deref() {
            Some(id) => state.chat_delivery_degraded(id),
            None => {
                // New-chat canvas: judge by the picked target device.
                let remote_target = state
                    .effective_device_id()
                    .is_some_and(|id| state.local_device_id.as_deref() != Some(id.as_str()));
                remote_target
                    && (state.connectivity.state == S::Reconnecting
                        || state
                            .effective_device_id()
                            .is_some_and(|id| !state.device_online(&id, now)))
            }
        };
        degraded.then(|| {
            TrayPill::new("tray-reconnecting", "Reconnecting")
                .glyph(icons::REFRESH)
                .subtitle("Messages will send once the connection recovers.")
        })
    }

    // ---- attachments and annotations ----

    /// Annotation and context previews.
    fn attachment_row(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mut comments: Vec<StagedAnnotation> = self
            .staged_comments(cx)
            .into_iter()
            .map(StagedAnnotation::Code)
            .collect();
        comments.extend(
            self.staged_contexts(cx)
                .into_iter()
                .filter(|item| item.browser_annotation.is_some())
                .map(StagedAnnotation::Browser),
        );
        if comments.is_empty() {
            self.tray.annotations = AnnotationPreview::default();
        }
        let contexts: Vec<_> = self
            .staged_contexts(cx)
            .into_iter()
            .filter(|context| context.browser_annotation.is_none())
            .collect();
        if comments.is_empty() && contexts.is_empty() {
            return None;
        }
        let context_pills: Vec<AnyElement> = contexts
            .iter()
            .enumerate()
            .map(|(ix, context)| self.context_pill(ix, context, theme, window, cx))
            .collect();
        let pill = (!comments.is_empty()).then(|| self.annotation_pill(&comments, theme, cx));
        Some(
            div()
                .id("tray-attachments")
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .px(px(8.0))
                .py(px(6.0))
                .children(context_pills)
                .children(pill)
                .into_any_element(),
        )
    }

    /// One staged attachment: a 40px thumbnail (click previews it full size)
    /// or a file glyph, with a remove × revealed on hover.
    fn attachment_thumb(
        &self,
        ix: usize,
        tile: StagedTile,
        size: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group: SharedString = format!("tray-att-{}", tile.id).into();
        let over = tile.over;
        let marked = over || tile.missing.is_some();
        let frame = div()
            .id(("tray-att-thumb", ix))
            .size(px(size))
            .relative()
            .rounded(px(THUMB_RADIUS))
            .overflow_hidden()
            .border_1()
            .border_color(crate::theme::hairline(0.10))
            .tip(match &tile.missing {
                Some(reason) => reason.clone(),
                None if over => format!("{} · over the limit", tile.name),
                None => tile.name.clone(),
            });
        let is_file = tile.image.is_none();
        let frame = match tile.image {
            Some(image) => {
                let preview =
                    super::attachments::PreviewImage::new(tile.name.clone(), image.clone());
                frame
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        preview.viewer.reset();
                        this.preview = Some(preview.clone());
                        this.preview_focus_pending = true;
                        cx.notify();
                    }))
                    .child(
                        img(image)
                            .w(px(size - 2.0))
                            .h(px(size - 2.0))
                            .rounded(px(THUMB_RADIUS - 1.0))
                            .object_fit(ObjectFit::Cover),
                    )
            }
            None => {
                let id = tile.id.clone();
                let frame = frame
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label(format!("Preview {}", tile.name))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_file_preview(&id, cx)))
                    .bg(crate::theme::ink(0.04));
                match tile.document_image {
                    Some(image) => frame.child(
                        img(image)
                            .w(px(size - 2.0))
                            .h(px(size - 2.0))
                            .object_fit(ObjectFit::Contain),
                    ),
                    None => frame.flex().items_center().justify_center().child(
                        crate::file_icons::icon(
                            crate::file_icons::FileIconIdentity::file(&tile.name),
                            theme.appearance,
                        )
                        .size(px(22.0)),
                    ),
                }
            }
        };
        let frame = frame.when(is_file, |frame| {
            frame.child(crate::frost::layered(crate::attachments::file_type_badge(
                &tile.name,
            )))
        });
        let remove_id = tile.id.clone();
        // Over a refused message's limit, or its file is gone: dimmed, with a dashed amber edge
        // on its own layer so it stays crisp above the image.
        let frame = frame.when(marked, |frame| frame.opacity(0.45));
        let outline = marked.then(|| {
            crate::frost::layered(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(THUMB_RADIUS))
                    .border_1()
                    .border_dashed()
                    .border_color(theme.warning),
            )
        });
        div()
            .group(group.clone())
            .flex_none()
            .relative()
            .child(frame)
            .children(outline)
            // Own layer: images paint last in the frosted surface, so the
            // button would otherwise sit under the thumbnail.
            .child(crate::frost::layered(
                div()
                    .id(("tray-att-remove", ix))
                    .absolute()
                    .top(px(-4.0))
                    .right(px(-4.0))
                    .size(px(16.0))
                    .rounded_full()
                    .bg(theme.bg)
                    .border_1()
                    .border_color(theme.border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .opacity(0.0)
                    .group_hover(group, |s| s.opacity(1.0))
                    .role(gpui::Role::Button)
                    .aria_label(format!("Remove {}", tile.name))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.remove_attachment(&remove_id, cx);
                    }))
                    .child(
                        icon(icons::CLOSE)
                            .size(px(12.0))
                            .text_color(theme.text_muted),
                    ),
            ))
            .into_any_element()
    }

    /// Show staged images and files above the input.
    pub(super) fn render_image_strip(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let pdfs: Vec<_> = self
            .attached(cx)
            .iter()
            .filter_map(|att| {
                if !att.name.to_ascii_lowercase().ends_with(".pdf") {
                    return None;
                }
                let crate::attachments::AttachmentContent::File(bytes) = &att.content else {
                    return None;
                };
                Some((att.id.clone(), bytes.clone()))
            })
            .collect();
        self.document_thumbnails
            .retain(|id, _| pdfs.iter().any(|(held, _)| held == id));
        for (id, bytes) in pdfs {
            if self.document_thumbnails.contains_key(&id) {
                continue;
            }
            self.document_thumbnails.insert(id.clone(), None);
            cx.spawn(async move |this, cx| {
                let rendered = cx
                    .background_executor()
                    .spawn(async move { crate::attachments::render_pdf_page(bytes, 0, 256.0) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if !this.attached(cx).iter().any(|att| att.id == id) {
                        this.document_thumbnails.remove(&id);
                        return;
                    }
                    let image = rendered.map(|(png, _)| {
                        std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, png))
                    });
                    this.document_thumbnails.insert(id, image);
                    cx.notify();
                });
            })
            .detach();
        }
        // A draft a refused message returned to may hold more than its
        // computer takes: the files past the limit are marked.
        let over = match self.cloud_attachment_limit(cx) {
            Some(limit) => limit.over(self.attached(cx)),
            None => std::collections::HashSet::new(),
        };
        let tiles: Vec<_> = self
            .attached(cx)
            .iter()
            .map(|att| StagedTile {
                over: over.contains(&att.id),
                missing: att.missing().map(|missing| missing.why.sentence(&att.name)),
                id: att.id.clone(),
                name: self
                    .drafts
                    .original_name(&att.id)
                    .map(|name| name.to_string())
                    .unwrap_or_else(|| att.name.clone()),
                image: att.image().cloned(),
                document_image: self.document_thumbnails.get(&att.id).and_then(Clone::clone),
            })
            .collect();
        if tiles.is_empty() {
            return None;
        }
        Some(
            div()
                .id("composer-image-strip")
                .flex()
                .flex_wrap()
                .gap(px(super::STRIP_GAP))
                .px(px(super::STRIP_PAD_X))
                .pt(px(super::STRIP_PAD_TOP))
                .children(tiles.into_iter().enumerate().map(|(ix, tile)| {
                    self.attachment_thumb(ix, tile, super::STRIP_THUMB, theme, cx)
                }))
                .into_any_element(),
        )
    }

    /// One staged context item: the message badge it will become (hover or
    /// click shows its Markdown), with a remove ×.
    fn context_pill(
        &mut self,
        ix: usize,
        context: &crate::context_items::ContextItem,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let badge = crate::badges::MessageBadge {
            icon: icons::CHAT_ROUND_LINE,
            label: context.label.clone().into(),
            details: Vec::new(),
            markdown: Some(context.body.clone().into()),
        };
        let hover = theme.element_hover;
        let id = context.id.clone();
        let label = context.label.clone();
        let remove = div()
            .id(("tray-context-remove", ix))
            .size(px(20.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .role(gpui::Role::Button)
            .aria_label(format!("Remove {label}"))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let key = this.current_key.clone();
                this.state.update(cx, |state, cx| {
                    state.remove_context_item(&key, &id);
                    cx.notify();
                });
                cx.notify();
            }))
            .child(
                icon(icons::CLOSE)
                    .size(px(12.0))
                    .text_color(theme.text_muted),
            )
            .into_any_element();
        let render = if context.source_key.starts_with("browser-element:") {
            crate::badges::render_browser_context
        } else {
            crate::badges::render_with
        };
        render(
            format!("tray-context-{}", context.id),
            &badge,
            theme,
            Some(remove),
            window,
            cx,
        )
    }

    /// `ContextPill`: "{n} Annotations" with a clear-all ×; hovering opens
    /// the preview card listing each one.
    fn annotation_pill(
        &mut self,
        comments: &[StagedAnnotation],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = comments.len();
        let label: SharedString = if count == 1 {
            "1 Annotation".into()
        } else {
            format!("{count} Annotations").into()
        };
        let hover = theme.element_hover;
        let card = self
            .tray
            .annotations
            .open
            .then(|| self.annotation_card(comments, theme, cx));
        div()
            .id("tray-annotations")
            .relative()
            .h(px(28.0))
            .max_w_full()
            .flex()
            .items_center()
            .gap(px(6.0))
            .pl(px(10.0))
            .pr(px(4.0))
            .rounded_full()
            .border_1()
            .border_color(theme.border.opacity(0.5))
            .bg(theme.muted_fill().opacity(0.6))
            .text_size(px(TEXT_SIZE))
            .text_color(theme.text)
            .child(
                div()
                    .id("tray-annotations-trigger")
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label(label.clone())
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        this.annotation_trigger_hover(*hovered, cx)
                    }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let preview = &mut this.tray.annotations;
                        if preview.open && preview.pinned {
                            this.close_annotation_preview(cx);
                        } else {
                            preview.open = true;
                            preview.pinned = true;
                            preview.task = None;
                            cx.notify();
                        }
                    }))
                    .child(
                        icon(icons::CHAT_ROUND_LINE)
                            .size(px(GLYPH))
                            .text_color(theme.text_muted),
                    )
                    .child(div().min_w_0().truncate().child(label.clone())),
            )
            .child(
                div()
                    .id("tray-annotations-clear")
                    .size(px(20.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .role(gpui::Role::Button)
                    .aria_label(format!("Remove {label}"))
                    .tip("Remove all")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let key = this.current_key.clone();
                        this.state.update(cx, |state, cx| {
                            state.take_review_comments(&key);
                            let ids: Vec<_> = state
                                .context_items(&key)
                                .iter()
                                .filter(|item| item.browser_annotation.is_some())
                                .map(|item| item.id.clone())
                                .collect();
                            for id in ids {
                                state.remove_context_item(&key, &id);
                            }
                            cx.notify();
                        });
                        this.tray.annotations = AnnotationPreview::default();
                        cx.notify();
                    }))
                    .child(
                        icon(icons::CLOSE)
                            .size(px(12.0))
                            .text_color(theme.text_muted),
                    ),
            )
            .children(card.map(|card| {
                crate::popover::anchored_menu_above("tray-annotations-menu", card, None)
            }))
            .into_any_element()
    }

    /// The preview card: each annotation's file chip and comment, with a
    /// hover-revealed Edit (inline field; Enter saves, Esc cancels) and a
    /// remove ×.
    fn annotation_card(
        &mut self,
        comments: &[StagedAnnotation],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = theme.for_popup();
        let editing = self
            .tray
            .annotations
            .editing
            .as_ref()
            .map(|edit| (edit.id.clone(), edit.input.clone()));
        let hover = theme.element_hover;
        let rows = comments.iter().enumerate().map(|(ix, comment)| {
            let group: SharedString = format!("tray-annotation-{}", comment.id()).into();
            let editing_this = editing
                .as_ref()
                .filter(|(id, _)| *id == comment.id())
                .map(|(_, input)| input.clone());
            let id = comment.id().clone();
            let edit_button = if editing_this.is_some() {
                tray_icon_action(
                    ("tray-annotation-save", ix),
                    icons::CHECK,
                    "Save annotation",
                    ICON_ACTION,
                    &theme,
                )
                .on_click(cx.listener(|this, _, _, cx| this.commit_annotation_edit(cx)))
            } else {
                let body = comment.comment().to_owned();
                tray_icon_action(
                    ("tray-annotation-edit", ix),
                    icons::PEN,
                    "Edit annotation",
                    ICON_ACTION,
                    &theme,
                )
                .opacity(0.65)
                .group_hover(group.clone(), |s| s.opacity(1.0))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.begin_annotation_edit(id.clone(), body.clone(), window, cx)
                }))
            };
            let remove_id = comment.id().clone();
            let browser_annotation = matches!(comment, StagedAnnotation::Browser(_));
            let remove = tray_icon_action(
                ("tray-annotation-remove", ix),
                icons::CLOSE,
                "Remove annotation",
                ICON_ACTION,
                &theme,
            )
            .opacity(0.7)
            .group_hover(group.clone(), |s| s.opacity(1.0))
            .on_click(cx.listener(move |this, _, _, cx| {
                let key = this.current_key.clone();
                let id = remove_id.clone();
                this.state.update(cx, |state, cx| {
                    if browser_annotation {
                        state.remove_context_item(&key, &id);
                    } else {
                        state.remove_review_comment(&key, &id);
                    }
                    cx.notify();
                });
                if this
                    .tray
                    .annotations
                    .editing
                    .as_ref()
                    .is_some_and(|edit| edit.id == id)
                {
                    this.tray.annotations.editing = None;
                }
                cx.notify();
            }));
            let comment_body = match editing_this {
                Some(input) => div()
                    .w_full()
                    .min_h(px(28.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(theme.bg.opacity(0.7))
                    .border_1()
                    .border_color(theme.border.opacity(0.5))
                    .text_size(px(12.0))
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            this.tray.annotations.editing = None;
                            cx.notify();
                        }
                    }))
                    .child(input)
                    .into_any_element(),
                None => div()
                    .w_full()
                    .text_size(px(12.0))
                    .line_height(px(18.0))
                    .text_color(theme.text)
                    .child(SensitiveText::new(comment.comment().to_owned()))
                    .into_any_element(),
            };
            div()
                .id(("tray-annotation-row", ix))
                .group(group)
                .min_w_0()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .hover(move |s| s.bg(hover))
                .when(ix > 0, |el| {
                    el.border_t_1().border_color(theme.border.opacity(0.35))
                })
                .child(
                    div()
                        .size(px(20.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(theme.muted_fill())
                        .text_color(theme.text_muted)
                        .text_size(px(10.0))
                        .child((ix + 1).to_string()),
                )
                .child(annotation_anchor(comment, &theme))
                .child(div().flex_1())
                .child(edit_button)
                .child(remove)
                .child(comment_body)
        });
        crate::popover::popover_card(&theme)
            .id("tray-annotations-card")
            .w(px(416.0))
            .max_h(px(320.0))
            .p(px(8.0))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.tray.annotations.card_hovered = *hovered;
                if *hovered {
                    this.tray.annotations.task = None;
                } else {
                    this.schedule_annotation_close(cx);
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                // A press on the pill itself is the pill's click to handle.
                if !this.tray.annotations.trigger_hovered {
                    this.close_annotation_preview(cx);
                }
            }))
            .child(
                div()
                    .px(px(8.0))
                    .pt(px(2.0))
                    .pb(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(12.0))
                            .text_color(theme.text)
                            .child("Annotations"),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child("Review, edit, or remove before sending."),
                    ),
            )
            .child(
                div()
                    .id("tray-annotations-list")
                    .max_h(px(192.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(rows),
            )
            .into_any_element()
    }

    fn annotation_trigger_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        let preview = &mut self.tray.annotations;
        preview.trigger_hovered = hovered;
        if !hovered {
            self.schedule_annotation_close(cx);
            return;
        }
        if preview.open {
            preview.task = None;
            return;
        }
        preview.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PREVIEW_OPEN_DELAY).await;
            this.update(cx, |this, cx| {
                if this.tray.annotations.trigger_hovered {
                    this.tray.annotations.open = true;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn schedule_annotation_close(&mut self, cx: &mut Context<Self>) {
        let preview = &mut self.tray.annotations;
        if !preview.open || preview.pinned || preview.editing.is_some() {
            if !preview.open {
                preview.task = None;
            }
            return;
        }
        preview.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PREVIEW_CLOSE_GRACE).await;
            this.update(cx, |this, cx| {
                let preview = &this.tray.annotations;
                if !preview.pinned
                    && !preview.trigger_hovered
                    && !preview.card_hovered
                    && preview.editing.is_none()
                {
                    this.close_annotation_preview(cx);
                }
            })
            .ok();
        }));
    }

    fn close_annotation_preview(&mut self, cx: &mut Context<Self>) {
        let preview = &mut self.tray.annotations;
        preview.open = false;
        preview.pinned = false;
        preview.card_hovered = false;
        preview.task = None;
        preview.editing = None;
        cx.notify();
    }

    fn begin_annotation_edit(
        &mut self,
        id: String,
        body: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            let mut input = ComposerInput::new("Edit annotation", cx);
            input.set_text(body, cx);
            input
        });
        let submit = cx.subscribe(&input, |this: &mut Self, _, event, cx| {
            if matches!(event, ComposerInputEvent::Submitted) {
                this.commit_annotation_edit(cx);
            }
        });
        window.focus(&input.read(cx).focus_handle.clone(), cx);
        let preview = &mut self.tray.annotations;
        preview.open = true;
        preview.task = None;
        preview.editing = Some(AnnotationEdit {
            id,
            input,
            _submit: submit,
        });
        cx.notify();
    }

    fn commit_annotation_edit(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.tray.annotations.editing.take() else {
            return;
        };
        let body = edit.input.read(cx).text().trim().to_string();
        if !body.is_empty() {
            let key = self.current_key.clone();
            self.state.update(cx, |state, cx| {
                if let Some(mut context) = state
                    .context_items(&key)
                    .iter()
                    .find(|item| item.id == edit.id && item.browser_annotation.is_some())
                    .cloned()
                {
                    context.update_browser_comment(body);
                    state.add_context_item(&key, context);
                } else {
                    state.update_review_comment_body(&key, &edit.id, body);
                }
                cx.notify();
            });
        }
        cx.notify();
    }

    // ---- provider sign-in and errors ----

    fn watch_usage_recovery(&mut self, chat: &str, key: &str, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let target = self.login_target(cx);
        // This computer answers in place. Another one is asked over the
        // network, for as long as the chat stays open.
        let pause = Duration::from_secs(if target.is_some() { 30 } else { 2 });
        if self.tray.usage_recovery.as_ref().is_some_and(|r| {
            r.key == key && r.target == target && r.engine.same_connection(&engine)
        }) {
            return;
        }
        let params = login_params(&target, serde_json::json!({"chatId": chat}));
        let key = key.to_owned();
        let watch_key = key.clone();
        let watched_chat = chat.to_owned();
        let watch_engine = engine.clone();
        let task = cx.spawn(async move |this, cx| {
            loop {
                let Ok(revision) = this.update(cx, |this, cx| {
                    if this.state.read(cx).selected_chat.as_deref() != Some(watched_chat.as_str()) {
                        this.tray.usage_recovery = None;
                        return None;
                    }
                    this.tray
                        .usage_recovery
                        .as_ref()
                        .filter(|r| r.key == watch_key && !r.busy)
                        .map(|r| r.revision)
                }) else {
                    return;
                };
                if let Some(revision) = revision
                    && let Ok(status) = watch_engine
                        .client()
                        .call_as::<UsageResumeStatus>(methods::GET_USAGE_RESUME, params.clone())
                        .await
                {
                    this.update(cx, |this, cx| {
                        let Some(r) =
                            this.tray.usage_recovery.as_mut().filter(|r| {
                                r.key == watch_key && r.revision == revision && !r.busy
                            })
                        else {
                            return;
                        };
                        if r.status != status {
                            r.status = status;
                            cx.notify();
                        }
                    })
                    .ok();
                }
                cx.background_executor().timer(pause).await;
            }
        });
        self.account_usage
            .update(cx, |usage, cx| usage.show_limit(cx));
        self.tray.usage_recovery = Some(UsageRecovery {
            key,
            target,
            engine,
            status: Default::default(),
            busy: false,
            revision: 0,
            error: None,
            _task: task,
        });
    }

    fn directory_deleted_showing(&self, chat: &str) -> bool {
        self.tray.directory_check.as_ref().is_some_and(|check| {
            check.chat == chat
                && check
                    .status
                    .as_ref()
                    .is_some_and(|status| !status.exists && status.restorable)
        })
    }

    fn directory_deleted_row(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<TrayPill> {
        if self.native_cloud_task() {
            self.tray.directory_check = None;
            return None;
        }
        let (chat, cwd, engine) = {
            let state = self.state.read(cx);
            let row = state.selected_chat_row()?;
            let cwd = row
                .cwd
                .as_deref()
                .map(str::trim)
                .filter(|c| !c.is_empty())?
                .to_string();
            (row.id.clone(), cwd, state.engine().cloned())
        };
        let needs_check = self
            .tray
            .directory_check
            .as_ref()
            .is_none_or(|check| check.chat != chat || check.cwd != cwd);
        if needs_check {
            let Some(engine) = engine else {
                self.tray.directory_check = None;
                return None;
            };
            let check_chat = chat.clone();
            let check_cwd = cwd.clone();
            let task = cx.spawn(async move |this, cx| {
                let result = engine
                    .client()
                    .call_as::<ChatDirectoryStatus>(
                        methods::CHECK_CHAT_DIRECTORY,
                        serde_json::json!({ "chatId": check_chat }),
                    )
                    .await;
                if let Ok(status) = result {
                    this.update(cx, |this, cx| {
                        if let Some(check) = this
                            .tray
                            .directory_check
                            .as_mut()
                            .filter(|c| c.chat == check_chat && c.cwd == check_cwd)
                        {
                            check.status = Some(status);
                            check._task = None;
                            cx.notify();
                        }
                    })
                    .ok();
                }
            });
            self.tray.directory_check = Some(DirectoryCheck {
                chat: chat.clone(),
                cwd: cwd.clone(),
                status: None,
                restoring: false,
                error: None,
                _task: Some(task),
            });
            return None;
        }
        let check = self.tray.directory_check.as_ref()?;
        let status = check.status.as_ref()?;
        if status.exists || !status.restorable {
            return None;
        }
        let subtitle = check
            .error
            .clone()
            .unwrap_or_else(|| status.cwd.clone().unwrap_or_else(|| check.cwd.clone()));
        let restoring = check.restoring;
        let restore_chat = chat.clone();
        let restore_button = tray_text_action(
            "tray-restore-directory",
            if restoring { "Restoring…" } else { "Restore" },
            None,
            theme,
        )
        .when(!restoring, |el| {
            el.on_click(cx.listener(move |this, _, _, cx| {
                this.restore_chat_directory(&restore_chat, cx);
            }))
        });
        Some(
            TrayPill::new("tray-directory-deleted", "Directory deleted")
                .tone(TrayTone::Danger)
                .glyph(icons::ALERT_CIRCLE)
                .subtitle(subtitle)
                .action(restore_button),
        )
    }

    fn restore_chat_directory(&mut self, chat: &str, cx: &mut Context<Self>) {
        let (engine, row_cwd) = {
            let state = self.state.read(cx);
            let cwd = state
                .selected_chat_row()
                .filter(|r| r.id == chat)
                .and_then(|r| r.cwd.clone())
                .unwrap_or_default();
            (state.engine().cloned(), cwd)
        };
        let Some(engine) = engine else {
            return;
        };
        if self
            .tray
            .directory_check
            .as_ref()
            .is_some_and(|c| c.chat == chat && c.restoring)
        {
            return;
        }
        let cwd = self
            .tray
            .directory_check
            .as_ref()
            .filter(|c| c.chat == chat && !c.cwd.is_empty())
            .map(|c| c.cwd.clone())
            .unwrap_or(row_cwd);
        self.tray.directory_check = Some(DirectoryCheck {
            chat: chat.to_string(),
            cwd: cwd.clone(),
            status: Some(ChatDirectoryStatus {
                exists: false,
                cwd: (!cwd.is_empty()).then(|| cwd.clone()),
                restorable: true,
            }),
            restoring: true,
            error: None,
            _task: None,
        });
        let chat_id = chat.to_string();
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(
                    methods::RESTORE_CHAT_DIRECTORY,
                    serde_json::json!({ "chatId": chat_id }),
                )
                .await;
            this.update(cx, |this, cx| {
                if let Some(check) = this
                    .tray
                    .directory_check
                    .as_mut()
                    .filter(|c| c.chat == chat_id && c.cwd == cwd)
                {
                    check.restoring = false;
                    match result {
                        Ok(_) => {
                            check.error = None;
                            check.status = Some(ChatDirectoryStatus {
                                exists: true,
                                cwd: Some(cwd.clone()),
                                restorable: false,
                            });
                            if let Some((err_id, err_msg)) =
                                latest_transcript_error(&this.state.read(cx).transcript)
                            {
                                let kind = classify_provider_error(&err_msg);
                                if kind == ProviderErrorKind::MissingWorkingDirectory
                                    || err_msg
                                        .to_ascii_lowercase()
                                        .contains("harness binary not found")
                                {
                                    this.tray.dismissed_errors.insert(chat_id.clone(), err_id);
                                }
                            }
                        }
                        Err(error) => {
                            check.error = Some(error.to_string());
                        }
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn change_usage_recovery(&mut self, chat: &str, enabled: Option<bool>, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let target = self.login_target(cx);
        let Some(r) = self.tray.usage_recovery.as_mut().filter(|r| !r.busy) else {
            return;
        };
        r.busy = true;
        r.revision = r.revision.wrapping_add(1);
        r.error = None;
        let key = r.key.clone();
        let mut params = login_params(&target, serde_json::json!({"chatId": chat}));
        let method = if let Some(enabled) = enabled {
            params["enabled"] = enabled.into();
            methods::SET_USAGE_RESUME
        } else {
            methods::RESUME_USAGE_LIMIT
        };
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<UsageResumeStatus>(method, params)
                .await;
            this.update(cx, |this, cx| {
                if let Some(r) = this.tray.usage_recovery.as_mut().filter(|r| r.key == key) {
                    r.busy = false;
                    match result {
                        Ok(status) => r.status = status,
                        Err(error) => r.error = Some(error.to_string()),
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// The sign-in row and the last turn's recovery actions.
    fn provider_rows(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> (Option<TrayPill>, Option<TrayPill>) {
        let harness = self.provider(cx);
        let label = harness.map_or("your provider", crate::settings::accounts::provider_name);
        // A failed send in this composer outranks the transcript's error.
        // A new cloud chat's failure is its status line (with Retry and
        // Delete), not a second notice.
        if let Some(message) = self
            .visible_failure()
            .filter(|_| !self.cloud_launch_pending(cx))
        {
            let offline = message.as_ref() == "Engine not connected";
            let configuration = is_configuration_notice(
                message.as_ref(),
                self.failure_key.as_deref(),
                self.state.read(cx).configuration_notice().as_ref(),
            );
            let cloud_launch = self.cloud.request.is_some();
            let sign_in = if cloud_launch {
                None
            } else {
                self.sign_in_row(None, harness, label, theme, cx)
            };
            let actions = if configuration {
                vec![
                    tray_text_action("refresh-chat-choices", "Refresh access", None, theme)
                        .on_click(cx.listener(|this, _, _, cx| {
                            crate::state::AppState::refresh_access(this.state.clone(), cx);
                            this.permission_open = false;
                            cx.notify();
                        }))
                        .into_any_element(),
                ]
            } else if opens_billing(message.as_ref()) {
                // Cloud refused it for the plan: billing is where it's fixed.
                vec![
                    tray_text_action("open-billing-cloud-send", "Open Billing", None, theme)
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(crate::shell::OpenBilling), cx)
                        })
                        .into_any_element(),
                ]
            } else if cloud_launch {
                vec![
                    tray_text_action("retry-cloud-launch", "Retry", None, theme)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let text = this.input.read(cx).text().to_owned();
                            this.send_cloud(text, cx);
                        }))
                        .into_any_element(),
                ]
            } else {
                Vec::new()
            };
            let (title, subtitle) = if offline {
                ("Engine not connected", None)
            } else if configuration {
                ("Chat choices unavailable", Some(message.to_string()))
            } else {
                (
                    "Couldn't send",
                    Some(send_failure_detail(&message).to_owned()),
                )
            };
            let pill = self.error_pill(
                "tray-send-error",
                if offline {
                    TrayTone::Warning
                } else {
                    TrayTone::Danger
                },
                if offline {
                    icons::WIFI_OFF
                } else {
                    icons::ALERT_CIRCLE
                },
                title,
                subtitle,
                message.to_string(),
                actions,
                theme,
                cx.listener(|this, _, _, cx| {
                    this.failure = None;
                    this.failure_key = None;
                    cx.notify();
                }),
                cx,
            );
            return (sign_in, Some(pill));
        }
        let live = self.run_live(cx);
        let (chat, error, entries_prompt) = {
            let state = self.state.read(cx);
            let Some(chat) = state.selected_chat.clone() else {
                return (None, None);
            };
            let error = latest_transcript_error(&state.transcript);
            (chat, error, last_prompt_text(&state.transcript))
        };
        let error =
            error.filter(|(id, _)| !live && self.tray.dismissed_errors.get(&chat) != Some(id));
        let kind = error
            .as_ref()
            .map(|(_, message)| classify_provider_error(message));
        if kind == Some(ProviderErrorKind::UsageLimit) {
            self.watch_usage_recovery(&chat, &error.as_ref().unwrap().0, cx);
        } else {
            self.tray.usage_recovery = None;
        }
        let can_sign_in = harness.is_some_and(crate::settings::accounts::signs_in);
        let signed_in = error
            .as_ref()
            .is_some_and(|(id, _)| self.tray.signed_in_errors.contains(id));
        if kind == Some(ProviderErrorKind::SignIn) && can_sign_in && !signed_in {
            let error_id = error.as_ref().map(|(id, _)| id.clone());
            return (self.sign_in_row(error_id, harness, label, theme, cx), None);
        }
        let sign_in = self.sign_in_row(None, harness, label, theme, cx);
        let Some(((error_id, message), kind)) = error.zip(kind) else {
            return (sign_in, None);
        };
        if kind == ProviderErrorKind::MissingWorkingDirectory
            && self.directory_deleted_showing(&chat)
        {
            return (sign_in, None);
        }
        let (tone, glyph) = match kind {
            ProviderErrorKind::UsageLimit => (TrayTone::Warning, icons::DASHBOARD_SPEED),
            ProviderErrorKind::Reconnecting => (TrayTone::Default, icons::REFRESH),
            _ => (TrayTone::Danger, icons::ALERT_CIRCLE),
        };
        let mut actions = Vec::new();
        let draft_empty = !composer_has_content(
            self.input.read(cx).text(),
            self.staged().len() + self.staged_appshots().len(),
            self.staged_note_count(cx),
        );
        let pending = self
            .tray
            .usage_recovery
            .as_ref()
            .and_then(|r| r.status.pending.as_ref());
        let reset_at = pending.and_then(|p| p.resets_at);
        let auto_resume = pending.is_some_and(|p| p.enabled);
        let has_pending = pending.is_some();
        if kind == ProviderErrorKind::UsageLimit && has_pending {
            let resume_chat = chat.clone();
            actions.push(
                tray_text_action("tray-limit-resume", "Resume now", None, theme)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change_usage_recovery(&resume_chat, None, cx)
                    }))
                    .into_any_element(),
            );
            if reset_at.is_some() {
                let schedule_chat = chat.clone();
                actions.push(
                    tray_text_action(
                        "tray-limit-schedule",
                        if auto_resume { "Cancel" } else { "Auto-resume" },
                        None,
                        theme,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change_usage_recovery(&schedule_chat, Some(!auto_resume), cx)
                    }))
                    .into_any_element(),
                );
            }
        }
        // The harness already queued the owner's message before recovering
        // the interrupted call. Sending the original prompt again duplicates it.
        let resume_intern = interrupted_intern_action(&message);
        let retry = if resume_intern {
            Some("Continue".to_string())
        } else {
            entries_prompt.filter(|_| interrupted_tool(&message).is_none())
        };
        if kind == ProviderErrorKind::MissingWorkingDirectory {
            let restore_chat = chat.clone();
            let restoring = self
                .tray
                .directory_check
                .as_ref()
                .is_some_and(|c| c.chat == chat && c.restoring);
            actions.push(
                tray_text_action(
                    "tray-error-restore-directory",
                    if restoring { "Restoring…" } else { "Restore" },
                    None,
                    theme,
                )
                .when(!restoring, |el| {
                    el.on_click(cx.listener(move |this, _, _, cx| {
                        this.restore_chat_directory(&restore_chat, cx);
                    }))
                })
                .into_any_element(),
            );
        }
        if let Some(prompt) = retry.filter(|_| {
            draft_empty
                && kind != ProviderErrorKind::Reconnecting
                && kind != ProviderErrorKind::MissingWorkingDirectory
                && !has_pending
        }) {
            let retry_chat = chat.clone();
            let retry_id = error_id.clone();
            actions.push(
                tray_text_action(
                    "tray-error-retry",
                    if resume_intern { "Continue" } else { "Retry" },
                    None,
                    theme,
                )
                .debug_selector(|| "tray-error-retry".into())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tray
                        .dismissed_errors
                        .insert(retry_chat.clone(), retry_id.clone());
                    let queue = this.run_live(cx);
                    this.send(prompt.clone(), queue, false, false, cx);
                }))
                .into_any_element(),
            );
        }
        let proxy = (harness == Some(HarnessId::ClaudeProxy))
            .then(|| proxy_error_copy(kind, &message))
            .flatten();
        if proxy.is_some() {
            actions.push(
                tray_text_action("tray-error-proxy-settings", "Settings", None, theme)
                    .debug_selector(|| "tray-error-proxy-settings".into())
                    .on_click(
                        cx.listener(|this, _, window, cx| this.open_proxy_settings(window, cx)),
                    )
                    .into_any_element(),
            );
        }
        if kind == ProviderErrorKind::UsageLimit && self.has_other_accounts(harness, cx) {
            actions.push(
                tray_text_action("tray-error-switch", "Switch account", None, theme)
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(ComposerEvent::WorkspaceCommand(WorkspaceCommand::Accounts));
                    }))
                    .into_any_element(),
            );
        }
        let dismiss_chat = chat.clone();
        let dismiss_id = error_id.clone();
        let (title, subtitle) = if resume_intern {
            (
                "Paused".into(),
                "Continue to pick up your last request.".to_string(),
            )
        } else if let Some((title, subtitle)) = proxy {
            (title, subtitle.to_string())
        } else if signed_in {
            let next = if actions.is_empty() {
                "Send a message"
            } else {
                "Retry"
            };
            (
                "Signed in".into(),
                format!("{next} to pick this chat back up."),
            )
        } else {
            (
                provider_error_copy(kind).into(),
                first_line(&message).to_string(),
            )
        };
        let subtitle = if kind == ProviderErrorKind::UsageLimit {
            self.tray
                .usage_recovery
                .as_ref()
                .and_then(|r| r.error.clone())
                .unwrap_or_else(|| {
                    reset_at
                        .and_then(chrono::DateTime::from_timestamp_millis)
                        .map(|at| {
                            format!(
                                "{} at {}",
                                if auto_resume { "Resumes" } else { "Resets" },
                                reset_time(at.with_timezone(&chrono::Local), chrono::Local::now())
                            )
                        })
                        .unwrap_or_else(|| "Resume when your limit resets.".into())
                })
        } else {
            subtitle
        };
        let pill = self.error_pill(
            "tray-provider-error",
            tone,
            glyph,
            title,
            Some(subtitle),
            message,
            actions,
            theme,
            cx.listener(move |this, _, _, cx| {
                this.tray
                    .dismissed_errors
                    .insert(dismiss_chat.clone(), dismiss_id.clone());
                cx.notify();
            }),
            cx,
        );
        (sign_in, Some(pill))
    }

    /// An error row: click expands the full, selectable message; Copy and
    /// Dismiss always trail the row's own recovery actions.
    #[allow(clippy::too_many_arguments)]
    fn error_pill(
        &self,
        id: &'static str,
        tone: TrayTone,
        glyph: &'static str,
        title: impl Into<SharedString>,
        subtitle: Option<String>,
        message: String,
        actions: Vec<AnyElement>,
        theme: &Theme,
        dismiss: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> TrayPill {
        let title = title.into();
        let expanded = self.tray.expanded_error.as_deref() == Some(message.as_str());
        let toggle = message.clone();
        let copy = message.clone();
        let mut pill = TrayPill::new(id, title.clone()).tone(tone).glyph(glyph);
        if let Some(subtitle) = subtitle.filter(|subtitle| subtitle.as_str() != &*title) {
            pill = pill.subtitle(subtitle);
        }
        let weak = cx.weak_entity();
        pill = pill.on_click(
            if expanded {
                format!("Collapse {title}")
            } else {
                format!("Expand {title}")
            },
            move |_, _, cx| {
                let toggle = toggle.clone();
                weak.update(cx, |this, cx| {
                    this.tray.expanded_error = (!expanded).then_some(toggle);
                    cx.notify();
                })
                .ok();
            },
        );
        for action in actions {
            pill = pill.action(action);
        }
        pill.action(
            tray_icon_action(
                SharedString::from(format!("{id}-copy")),
                icons::COPY,
                "Copy details",
                ICON_ACTION,
                theme,
            )
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()));
            }),
        )
        .action(
            tray_icon_action(
                SharedString::from(format!("{id}-dismiss")),
                icons::CLOSE,
                "Dismiss",
                ICON_ACTION,
                theme,
            )
            .on_click(dismiss),
        )
        .expanded(expanded.then(|| {
            div()
                .id(SharedString::from(format!("{id}-message")))
                .max_h(px(160.0))
                .overflow_y_scroll()
                // Under the title, not the icon, and clear of the row's
                // trailing actions on the right.
                .pl(px(ROW_TEXT_INSET))
                .pr(px(ROW_PAD_X))
                .pt(px(6.0))
                .pb(px(10.0))
                .text_size(px(TEXT_SIZE))
                .line_height(px(LINE_HEIGHT))
                .text_color(theme.text_muted)
                // The full provider text; Copy puts it on the clipboard.
                .child(SensitiveText::new(message))
                .into_any_element()
        }))
    }

    fn open_proxy_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let device = state
            .selected_chat_row()
            .map(|chat| chat.device_id.clone())
            .or_else(|| state.effective_device_id());
        if let Some(device) = device {
            window.dispatch_action(Box::new(crate::shell::OpenProxySettings(device)), cx);
        }
    }

    fn provider(&self, cx: &App) -> Option<HarnessId> {
        let resolved = self.pickers.read(cx).resolved(cx);
        resolved
            .harness
            .map(|harness| crate::pickers::entry(harness, &resolved.model_options))
    }

    fn has_other_accounts(&self, harness: Option<HarnessId>, cx: &App) -> bool {
        let Some(harness) = harness.filter(|h| crate::settings::accounts::switches_accounts(*h))
        else {
            return false;
        };
        use crate::settings::accounts::AccountsSnapshotCache;
        let target = self.login_target(cx);
        let key = AccountsSnapshotCache::key(self.state.read(cx), target.as_deref());
        cx.try_global::<AccountsSnapshotCache>()
            .and_then(|cache| cache.0.get(&key))
            .is_some_and(|snapshot| {
                crate::settings::accounts::provider_accounts(snapshot, harness).len() > 1
            })
    }

    /// The chat's device when it is another computer (logins are per device).
    fn login_target(&self, cx: &App) -> Option<String> {
        let state = self.state.read(cx);
        state
            .selected_chat_row()
            .map(|chat| chat.device_id.clone())
            .filter(|device| state.local_device_id.as_ref() != Some(device))
    }

    /// "Signed out of {label}" for an auth failure (`error_id`), or while a
    /// sign-in started here is in flight or failed.
    fn sign_in_row(
        &self,
        error_id: Option<String>,
        harness: Option<HarnessId>,
        label: &'static str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<TrayPill> {
        let chat = self.state.read(cx).selected_chat.clone()?;
        let login = self.tray.login.as_ref().filter(|login| login.chat == chat);
        if error_id.is_none() && login.is_none() {
            return None;
        }
        let harness = harness?;
        let busy = login.is_some_and(|login| !matches!(login.step, LoginStep::Failed(_)));
        let subtitle: SharedString = match login.map(|login| &login.step) {
            Some(LoginStep::Starting) => format!("Starting {label} sign-in…").into(),
            Some(LoginStep::Waiting { message }) => message
                .clone()
                .unwrap_or_else(|| "Waiting for browser sign-in…".into())
                .into(),
            Some(LoginStep::PasteCode {
                submitting: true, ..
            }) => "Verifying sign-in…".into(),
            Some(LoginStep::PasteCode { error, .. }) => error
                .clone()
                .unwrap_or_else(|| {
                    "Finish in your browser, then paste the sign-in code below.".into()
                })
                .into(),
            Some(LoginStep::Failed(reason)) => reason.clone().into(),
            None => "Sign in to continue this chat.".into(),
        };
        let mut pill =
            TrayPill::new("tray-sign-in", format!("Signed out of {label}")).subtitle(subtitle);
        pill = if busy {
            pill.icon_element(crate::loaders::mini_glyph_spinner(
                "tray-sign-in-spinner",
                2.5,
                theme.loader_glyph(),
                cx.entity_id(),
                cx,
            ))
        } else {
            pill.glyph(icons::LOGOUT_2)
        };
        if let Some(login) = login
            && let LoginStep::PasteCode { submitting, .. } = &login.step
            && let Some(input) = &login.code_input
        {
            pill = pill.expanded(Some(
                div()
                    .px(px(ROW_PAD_X))
                    .pb(px(8.0))
                    .child(crate::popover::dialog_field(
                        input.clone().into_any_element(),
                    ))
                    .into_any_element(),
            ));
            if !submitting {
                pill = pill.action(
                    tray_text_action("tray-sign-in-submit", "Finish sign-in", None, theme)
                        .on_click(cx.listener(|this, _, _, cx| this.submit_tray_login_code(cx))),
                );
            }
        }
        if harness == HarnessId::ClaudeCode
            && login.is_some_and(|login| {
                matches!(login.step, LoginStep::Waiting { .. } | LoginStep::Failed(_))
            })
        {
            let error_id = login.and_then(|login| login.error_id.clone());
            pill = pill.action(
                tray_text_action("tray-sign-in-use-code", "Use a code", None, theme).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.start_tray_login(harness, error_id.clone(), true, cx)
                    }),
                ),
            );
        }
        if busy {
            if let Some(url) = login.and_then(|login| login.url.clone()) {
                pill = pill.action(
                    tray_text_action(
                        "tray-sign-in-reopen",
                        "Open browser again",
                        Some(icons::ARROW_UP_RIGHT),
                        theme,
                    )
                    .on_click(move |_, _, cx| crate::settings::accounts::open_login_url(&url, cx)),
                );
            }
            pill = pill.action(
                tray_text_action("tray-sign-in-cancel", "Cancel", None, theme)
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_tray_login(cx))),
            );
        } else {
            let failed = login.is_some();
            let error_id = error_id.or_else(|| login.and_then(|login| login.error_id.clone()));
            pill = pill.action(
                tray_text_action(
                    "tray-sign-in-start",
                    if failed { "Retry" } else { "Sign in" },
                    None,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.start_tray_login(harness, error_id.clone(), false, cx)
                })),
            );
        }
        Some(pill)
    }

    /// Sign in on the chat's execution host without leaving the conversation.
    fn start_tray_login(
        &mut self,
        harness: HarnessId,
        error_id: Option<String>,
        paste_code: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.state.read(cx).selected_chat.clone() else {
            return;
        };
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            self.show_error("Engine not connected", cx);
            return;
        };
        self.cancel_tray_login(cx);
        self.tray.login_attempts += 1;
        let attempt = self.tray.login_attempts;
        let target = self.login_target(cx);
        let params = login_params(
            &target,
            serde_json::json!({ "harness": harness, "pasteCode": paste_code }),
        );
        let task = cx.spawn(async move |this, cx| {
            let start = engine
                .client()
                .call(methods::START_AGENT_LOGIN, params)
                .await
                .map_err(|e| e.to_string())
                .and_then(|value| {
                    serde_json::from_value::<AgentLoginStart>(value).map_err(|e| e.to_string())
                });
            let poll = this
                .update(cx, |this, cx| {
                    this.apply_tray_login_start(attempt, start, cx)
                })
                .ok()
                .flatten();
            let Some(poll) = poll else {
                return;
            };
            loop {
                cx.background_executor().timer(LOGIN_POLL).await;
                let result = engine
                    .client()
                    .call(methods::POLL_AGENT_LOGIN, poll.clone())
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|value| {
                        serde_json::from_value::<AgentLoginPoll>(value)
                            .map_err(|_| "malformed reply".to_string())
                    });
                match this.update(cx, |this, cx| {
                    this.apply_tray_login_poll(attempt, result, cx)
                }) {
                    Ok(false) => {}
                    Ok(true) | Err(_) => break,
                }
            }
        });
        self.tray.login = Some(TrayLogin {
            chat,
            error_id,
            target,
            attempt,
            login_id: None,
            url: None,
            step: LoginStep::Starting,
            code_input: None,
            _code_events: None,
            _task: Some(task),
        });
        cx.notify();
    }

    /// Fold StartAgentLogin in; returns the poll params when the browser
    /// flow should be polled.
    fn apply_tray_login_start(
        &mut self,
        attempt: u64,
        result: Result<AgentLoginStart, String>,
        cx: &mut Context<Self>,
    ) -> Option<serde_json::Value> {
        let login = self
            .tray
            .login
            .as_mut()
            .filter(|login| login.attempt == attempt)?;
        let poll = match result {
            Ok(start) => {
                if !start.url.is_empty() {
                    crate::settings::accounts::open_login_url(&start.url, cx);
                    login.url = Some(start.url.clone());
                }
                login.login_id = Some(start.login_id.clone());
                if start.mode == AgentLoginMode::PasteCode {
                    let input = cx.new(|cx| {
                        ComposerInput::new("Paste the authorization code", cx)
                            .with_single_line()
                            .with_sensitive_text()
                    });
                    login._code_events =
                        Some(cx.subscribe(&input, |this: &mut Self, _, event, cx| {
                            if matches!(event, ComposerInputEvent::Submitted) {
                                this.submit_tray_login_code(cx);
                            }
                        }));
                    login.code_input = Some(input);
                    login.step = LoginStep::PasteCode {
                        submitting: false,
                        error: None,
                    };
                    cx.notify();
                    return None;
                }
                login.step = LoginStep::Waiting { message: None };
                Some(login_params(
                    &login.target,
                    serde_json::json!({ "loginId": start.login_id }),
                ))
            }
            Err(error) => {
                login.step = LoginStep::Failed(format!("Couldn't start the sign-in: {error}"));
                None
            }
        };
        cx.notify();
        poll
    }

    fn submit_tray_login_code(&mut self, cx: &mut Context<Self>) {
        let Some(login) = self.tray.login.as_mut() else {
            return;
        };
        if !matches!(
            login.step,
            LoginStep::PasteCode {
                submitting: false,
                ..
            }
        ) {
            return;
        }
        let Some(input) = &login.code_input else {
            return;
        };
        let code = input.read(cx).text().trim().to_string();
        let Some(login_id) = login.login_id.clone().filter(|_| !code.is_empty()) else {
            return;
        };
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let attempt = login.attempt;
        let params = login_params(
            &login.target,
            serde_json::json!({ "loginId": login_id, "code": code }),
        );
        login.step = LoginStep::PasteCode {
            submitting: true,
            error: None,
        };
        login._task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::COMPLETE_AGENT_LOGIN, params)
                .await;
            this.update(cx, |this, cx| {
                let Some(login) = this
                    .tray
                    .login
                    .as_mut()
                    .filter(|login| login.attempt == attempt)
                else {
                    return;
                };
                match result {
                    Ok(_) => {
                        crate::pickers::agent_accounts_changed(cx);
                        if let Some(login) = this.tray.login.take()
                            && let Some(error_id) = login.error_id
                        {
                            this.resume_after_sign_in(login.chat, error_id, cx);
                        }
                    }
                    Err(error) => {
                        login.step = LoginStep::PasteCode {
                            submitting: false,
                            error: Some(error.to_string()),
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Fold one poll in; `true` once polling is over.
    fn apply_tray_login_poll(
        &mut self,
        attempt: u64,
        result: Result<AgentLoginPoll, String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(login) = self
            .tray
            .login
            .as_mut()
            .filter(|login| login.attempt == attempt)
        else {
            return true;
        };
        let finished = match result {
            Ok(poll) => match poll.status {
                AgentLoginStatus::Done => {
                    crate::pickers::agent_accounts_changed(cx);
                    // Signed in: the auth failure is resolved, so the chat
                    // carries on without waiting for another send.
                    if let Some(login) = self.tray.login.take()
                        && let Some(error_id) = login.error_id
                    {
                        self.resume_after_sign_in(login.chat, error_id, cx);
                    }
                    true
                }
                AgentLoginStatus::Error => {
                    login.step = LoginStep::Failed(
                        poll.message
                            .unwrap_or_else(|| "The sign-in failed.".to_string()),
                    );
                    true
                }
                AgentLoginStatus::Pending => {
                    if let Some(url) = poll.url.filter(|url| login.url.as_ref() != Some(url)) {
                        crate::settings::accounts::open_login_url(&url, cx);
                        login.url = Some(url);
                    }
                    login.step = LoginStep::Waiting {
                        message: poll.message,
                    };
                    false
                }
            },
            Err(error) => {
                login.step = LoginStep::Failed(format!("Lost track of the sign-in: {error}"));
                true
            }
        };
        cx.notify();
        finished
    }

    /// Send the prompt an auth failure stopped again once its sign-in lands.
    /// Only while that chat is still open here and its last turn still ends
    /// in that failure; otherwise the failure stays, offering Retry.
    fn resume_after_sign_in(&mut self, chat: String, error_id: String, cx: &mut Context<Self>) {
        let prompt = {
            let state = self.state.read(cx);
            let current = state.selected_chat.as_deref() == Some(chat.as_str())
                && latest_transcript_error(&state.transcript).is_some_and(|(id, _)| id == error_id);
            current
                .then(|| last_prompt_text(&state.transcript))
                .flatten()
        };
        let resumed =
            prompt.is_some_and(|prompt| !self.run_live(cx) && self.send_reply(prompt, cx));
        if resumed {
            self.tray.dismissed_errors.insert(chat, error_id);
        } else {
            self.tray.signed_in_errors.insert(error_id);
        }
    }

    /// A sign-in landed from Settings: when it is the open chat's agent on
    /// the chat's device, and the chat's last turn ended signed out, carry on.
    pub(super) fn on_sign_in_landed(&mut self, cx: &mut Context<Self>) {
        let Some(landed) = cx.try_global::<crate::settings::accounts::SignInLanded>() else {
            return;
        };
        let (harness, target) = (landed.harness, landed.target_device.clone());
        if harness.is_none() || harness != self.provider(cx) || target != self.login_target(cx) {
            return;
        }
        let (chat, error) = {
            let state = self.state.read(cx);
            let Some(chat) = state.selected_chat.clone() else {
                return;
            };
            (chat, latest_transcript_error(&state.transcript))
        };
        let Some((error_id, message)) = error else {
            return;
        };
        if classify_provider_error(&message) != ProviderErrorKind::SignIn
            || self.tray.dismissed_errors.get(&chat) == Some(&error_id)
        {
            return;
        }
        // A tray sign-in still waiting on this chat is moot now.
        if self
            .tray
            .login
            .as_ref()
            .is_some_and(|login| login.chat == chat)
        {
            self.cancel_tray_login(cx);
        }
        self.resume_after_sign_in(chat, error_id, cx);
        cx.notify();
    }

    fn cancel_tray_login(&mut self, cx: &mut Context<Self>) {
        let Some(login) = self.tray.login.take() else {
            return;
        };
        if let (Some(login_id), false, Some(engine)) = (
            login.login_id.clone(),
            matches!(login.step, LoginStep::Failed(_)),
            self.state.read(cx).engine().cloned(),
        ) {
            let params = login_params(&login.target, serde_json::json!({ "loginId": login_id }));
            cx.spawn(async move |_, _| {
                if let Err(err) = engine
                    .client()
                    .call(methods::CANCEL_AGENT_LOGIN, params)
                    .await
                {
                    tracing::debug!(error = %err, "CancelAgentLogin failed (best-effort)");
                }
            })
            .detach();
        }
        cx.notify();
    }
}

/// What a thumbnail needs, copied out so rendering can borrow the composer.
enum StagedAnnotation {
    Code(crate::comments::ReviewComment),
    Browser(crate::context_items::ContextItem),
}
impl StagedAnnotation {
    fn id(&self) -> String {
        match self {
            Self::Code(item) => item.id.clone(),
            Self::Browser(item) => item.id.clone(),
        }
    }
    fn comment(&self) -> &str {
        match self {
            Self::Code(item) => &item.body,
            Self::Browser(item) => item
                .browser_annotation
                .as_ref()
                .map_or("", |annotation| annotation.comment.as_str()),
        }
    }
}
fn annotation_anchor(annotation: &StagedAnnotation, theme: &Theme) -> AnyElement {
    match annotation {
        StagedAnnotation::Code(item) => annotation_file_chip(item, theme),
        StagedAnnotation::Browser(item) => div()
            .id(gpui::SharedString::from(format!(
                "annotation-anchor-{}",
                item.id
            )))
            .min_w_0()
            .max_w(px(260.0))
            .flex()
            .items_center()
            .gap(px(5.0))
            .px(px(6.0))
            .py(px(3.0))
            .rounded(px(5.0))
            .bg(theme.muted_fill())
            .tip(
                item.browser_annotation
                    .as_ref()
                    .map(|annotation| {
                        format!("{}\n{}", annotation.page_url, annotation.target_details())
                    })
                    .unwrap_or_default(),
            )
            .child(
                icon(icons::BROWSER_SELECT)
                    .size(px(13.0))
                    .text_color(theme.accent),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.0))
                    .text_color(theme.text_muted)
                    .child(SensitiveText::new(item.label.clone())),
            )
            .into_any_element(),
    }
}

struct StagedTile {
    id: String,
    name: String,
    image: Option<std::sync::Arc<gpui::Image>>,
    document_image: Option<std::sync::Arc<gpui::Image>>,
    /// Pushes a refused message past what its computer takes.
    over: bool,
    /// Why its file can't be sent anymore.
    missing: Option<String>,
}

/// The annotation's anchor: file glyph, name and line in a quiet chip.
fn annotation_file_chip(comment: &crate::comments::ReviewComment, theme: &Theme) -> AnyElement {
    let path = comment.cite_path();
    let name = path.rsplit('/').next().unwrap_or(path).to_string();
    div()
        .flex_none()
        .max_w(relative(0.44))
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(6.0))
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(theme.border.opacity(0.45))
        .bg(theme.ink(0.05))
        .text_size(px(11.0))
        .child(
            crate::file_icons::icon(
                crate::file_icons::FileIconIdentity::file(&name),
                theme.appearance,
            )
            .size(px(14.0)),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_strong)
                .child(SensitiveText::new(name)),
        )
        .child(
            div()
                .flex_none()
                .text_color(theme.text_muted)
                .child(SharedString::from(format!(":{}", comment.line))),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Review fixtures
// ---------------------------------------------------------------------------

#[cfg(feature = "browser-fixture")]
impl Composer {
    /// Seed one tray state over the worked transcript: `offline`, `error`,
    /// `error-open`, `error-danger`, `signin`, `annotations`, `attachments`,
    /// `todo`, `todo-open`, `goal`, `goal-paused`, `goal-limit`, `goal-todo`,
    /// `queue`, `question`, `question-files`,
    /// `question-failed`, `question-answered`, `computers`,
    /// `computers-open`, or `stack` (several at once).
    pub fn fixture_seed_trays(&mut self, kind: &str, cx: &mut Context<Self>) {
        let usage_limit = "You've hit your usage limit for this plan. Your limit resets at 4:00 PM.\n\nAPI Error: 429 {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"This request would exceed your account's rate limit. Please try again later.\"}}";
        let failed = "The agent exited unexpectedly (exit status 1).\nstderr: error: could not read config file ~/.config/agent/settings.json: permission denied";
        self.fixture_reset_trays(cx);
        match kind {
            "offline" => self.fixture_offline(cx),
            "error" => self.fixture_error(usage_limit, cx),
            "error-open" => {
                self.fixture_error(usage_limit, cx);
                self.tray.expanded_error = Some(usage_limit.to_string());
            }
            "error-danger" => self.fixture_error(failed, cx),
            "signin" => self.fixture_error("Not logged in · Please run /login", cx),
            "annotations" => {
                self.fixture_annotations(cx);
                self.tray.annotations.open = true;
                self.tray.annotations.pinned = true;
            }
            "attachments" => self.fixture_attachments(cx),
            "background" => self.fixture_background(false, cx),
            "background-open" => self.fixture_background(true, cx),
            "todo" => self.fixture_todo(false, cx),
            "todo-open" => self.fixture_todo(true, cx),
            "goal" => self.fixture_goal("active", cx),
            "goal-paused" => self.fixture_goal("paused", cx),
            "goal-limit" => self.fixture_goal("usageLimited", cx),
            "goal-todo" => {
                self.fixture_goal("active", cx);
                self.fixture_todo(false, cx);
            }
            "queue" => self.fixture_queue(cx),
            "question" | "question-files" | "question-failed" | "question-answered" => {
                self.fixture_question(kind, cx)
            }
            // A lasting computer-request read failure, closed or opened.
            "computers" => self.fixture_seed_computer_read_failure(true),
            "computers-open" => {
                self.fixture_seed_computer_read_failure(true);
                self.readable_notices.toggle(&"computers-error".into());
            }
            "stack" => {
                self.fixture_offline(cx);
                self.fixture_annotations(cx);
                self.fixture_attachments(cx);
                self.fixture_error(failed, cx);
                self.fixture_todo(false, cx);
                self.fixture_queue(cx);
            }
            _ => {}
        }
        cx.notify();
    }

    /// Routes run in one window: undo the previous route's tray seed.
    fn fixture_reset_trays(&mut self, cx: &mut Context<Self>) {
        thread_local! {
            static CONNECTIVITY: std::cell::Cell<Option<zuse_protocol::ConnectivityState>> =
                const { std::cell::Cell::new(None) };
        }
        self.tray = TrayState::default();
        self.todo_panels.clear();
        self.fixture_seed_computer_read_failure(false);
        self.readable_notices = ReadableNotices::default();
        self.drafts.retain_files(&self.current_key, |_| false);
        let key = self.current_key.clone();
        self.state.update(cx, |state, cx| {
            let initial =
                CONNECTIVITY.with(|cell| *cell.get().get_or_insert(state.connectivity.state));
            CONNECTIVITY.with(|cell| cell.set(Some(initial)));
            state.connectivity.state = initial;
            state.take_review_comments(&key);
            state.queue.clear();
            state.thread_goal = None;
            cx.notify();
        });
    }

    /// A `/goal` 12m 14s in; an active one has its turn running.
    fn fixture_goal(&mut self, status: &str, cx: &mut Context<Self>) {
        let now = chrono::Utc::now();
        let active = status == "active";
        self.state.update(cx, |state, cx| {
            state.thread_goal = Some(zuse_protocol::ThreadGoal {
                objective: "Move every settings page to the new form, keep `cargo test -p zuse-ui` green, and write down what changed for the release notes".into(),
                status: status.into(),
                started_at: Some(now.timestamp_millis() - 734_000),
                time_used_seconds: (!active).then_some(734),
            });
            if let Some(chat_id) = state.selected_chat.clone() {
                let session = serde_json::from_value::<zuse_protocol::Session>(serde_json::json!({
                    "chatId": chat_id, "deviceId": "local",
                    "status": if active { "working" } else { "idle" },
                    "startedAt": now, "updatedAt": now,
                }))
                .expect("fixture session");
                state.apply_sessions(vec![session]);
            }
            cx.notify();
        });
    }

    fn fixture_offline(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.connectivity.state = zuse_protocol::ConnectivityState::Offline;
            cx.notify();
        });
    }

    pub(super) fn fixture_push_entry(&mut self, parts: Vec<MessagePart>, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            let mut entries = state.transcript.clone();
            let at = entries.last().map_or(0, |entry| entry.created_at) + 1_000;
            entries.push(SessionMessageEntry {
                id: format!("fixture-tray-{}", entries.len()),
                role: MessageRole::Assistant,
                parts,
                created_at: at,
                device_id: "local".into(),
                status: None,
                continuation_of: None,
                duration_ms: None,
            });
            state.apply_transcript(entries);
            cx.notify();
        });
    }

    fn fixture_error(&mut self, message: &str, cx: &mut Context<Self>) {
        self.fixture_push_entry(
            vec![MessagePart::Error {
                id: "e0".into(),
                message: message.into(),
            }],
            cx,
        );
    }

    /// Two running subagents and a background test run on the selected chat.
    fn fixture_background(&mut self, expand: bool, cx: &mut Context<Self>) {
        let now = chrono::Utc::now();
        let Some(chat_id) = self.state.read(cx).selected_chat.clone() else {
            return;
        };
        let spawn = |id: &str, name: &str| {
            serde_json::json!({
                "kind": "tool", "id": id, "resolved": false,
                "call": {"kind": "unknown", "name": name},
                "subagentRef": format!("{chat_id}--sub--{id}"), "subagentStatus": "running",
            })
        };
        let entry = serde_json::from_value::<SessionMessageEntry>(serde_json::json!({
            "id": "fixture-background", "role": "assistant", "deviceId": "local",
            "createdAt": now.timestamp_millis() - 734_000, "status": "complete",
            "parts": [
                spawn("bg1", "Agent: One cloud choice in composer pickers"),
                spawn("bg2", "Agent: Pin the first cloud message"),
                {"kind": "text", "id": "bg-text", "text": "Two agents are on it; the UI tests run in the background."},
            ],
        }))
        .expect("fixture entry");
        let session = serde_json::from_value::<zuse_protocol::Session>(serde_json::json!({
            "chatId": chat_id, "deviceId": "local", "status": "working",
            "startedAt": now - chrono::TimeDelta::seconds(734), "updatedAt": now,
            "runningSubagents": 2,
            "backgroundTasks": [{
                "id": "bg-tests", "kind": "shell", "description": "UI test suite",
                "command": "cargo test -p zuse-ui --lib",
                "startedAt": now - chrono::TimeDelta::seconds(192), "stoppable": true,
            }],
        }))
        .expect("fixture session");
        self.state.update(cx, |state, _| {
            let mut entries = state.transcript.clone();
            entries.push(entry);
            state.apply_transcript(entries);
            state.apply_sessions(vec![session]);
        });
        if expand {
            self.tray.background_open.insert(chat_id);
        }
    }

    fn fixture_todo(&mut self, expand: bool, cx: &mut Context<Self>) {
        use zuse_protocol::{TodoItem, TodoStatus, ToolCall};
        let items = vec![
            TodoItem::new("Read the auth redirect flow", TodoStatus::Completed),
            TodoItem::new(
                "Drop the token from the redirect target",
                TodoStatus::Completed,
            ),
            TodoItem::new(
                "Cover the expired-token path with a test",
                TodoStatus::InProgress,
            ),
            TodoItem::new("Update the onboarding copy", TodoStatus::Pending),
            TodoItem::new("Open a pull request", TodoStatus::Pending),
        ];
        // Keep the error (if any) last: the plan lands in an earlier entry.
        let error = self
            .state
            .read(cx)
            .transcript
            .last()
            .cloned()
            .filter(|entry| {
                entry
                    .parts
                    .iter()
                    .any(|part| matches!(part, MessagePart::Error { .. }))
            });
        if error.is_some() {
            self.state.update(cx, |state, _| {
                let mut entries = state.transcript.clone();
                entries.pop();
                state.apply_transcript(entries);
            });
        }
        self.fixture_push_entry(
            vec![MessagePart::Tool {
                id: "fixture-todo".into(),
                call: ToolCall::Todo { items },
                is_error: false,
                resolved: true,
                output: None,
                diff: None,
                output_ref: None,
                output_bytes: None,
                computer_label: None,
                diff_ref: None,
                diff_stats: None,
                subagent_ref: None,
                subagent_status: None,
                subagent_tail: None,
            }],
            cx,
        );
        if let Some(error) = error {
            self.fixture_push_entry(error.parts, cx);
        }
        // Unfinished lists open by default; the collapsed row is the
        // common sight.
        if !expand && let Some(chat) = self.state.read(cx).selected_chat.clone() {
            self.todo_panels.entry(chat).or_default().toggle(false);
        }
    }

    fn fixture_queue(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.queue = vec![
                zuse_doc::QueuedMessage::new(
                    "fixture-q1",
                    "Also cover the expired-token path",
                    "local",
                ),
                zuse_doc::QueuedMessage::new("fixture-q2", "Then open a pull request", "local"),
            ];
            cx.notify();
        });
    }

    fn fixture_annotations(&mut self, cx: &mut Context<Self>) {
        use crate::comments::{CommentSide, ReviewComment};
        let key = self.current_key.clone();
        self.state.update(cx, |state, cx| {
            for comment in [
                ReviewComment::new(
                    "crates/auth/src/redirect.rs",
                    CommentSide::New,
                    42,
                    "Strip the token before building the redirect target.",
                ),
                ReviewComment::file(
                    "apps/web/src/onboarding.tsx",
                    18,
                    "This copy still says \"workspace\"; use \"project\".",
                ),
                ReviewComment::new(
                    "crates/auth/tests/redirect.rs",
                    CommentSide::New,
                    7,
                    "Add a case for an expired token.",
                ),
            ] {
                state.add_review_comment(&key, comment);
            }
            cx.notify();
        });
    }

    fn fixture_attachments(&mut self, cx: &mut Context<Self>) {
        self.drafts
            .insert_files(&self.current_key, Self::fixture_pictures());
        cx.notify();
    }

    pub(super) fn fixture_pictures() -> Vec<super::StagedAttachment> {
        let colors = [[0x7c, 0xb3, 0x42], [0x3b, 0x82, 0xf6], [0xf5, 0x9e, 0x0b]];
        colors
            .iter()
            .enumerate()
            .map(|(ix, base)| {
                let image = image::RgbImage::from_fn(96, 96, |x, y| {
                    let shade = |c: u8, d: u32| (c as u32 * (160 + d) / 255).min(255) as u8;
                    image::Rgb([
                        shade(base[0], x),
                        shade(base[1], y),
                        shade(base[2], (x + y) / 2),
                    ])
                });
                let mut bytes = Vec::new();
                image::DynamicImage::ImageRgb8(image)
                    .write_to(
                        &mut std::io::Cursor::new(&mut bytes),
                        image::ImageFormat::Png,
                    )
                    .unwrap();
                let mut att = super::attachments::stage_clipboard_image(gpui::Image::from_bytes(
                    gpui::ImageFormat::Png,
                    bytes,
                ));
                att.id = format!("fixture-att-{ix}");
                att.name = format!("screenshot-{}.png", ix + 1);
                att
            })
            .collect()
    }
}

/// The row under a message held for an offline computer.
pub(crate) fn held_send_note(computer: &str) -> String {
    format!(
        "Sends when {} is back",
        crate::computers::run_on::mid_sentence(computer)
    )
}

/// The row under a message held for a thread still being restored.
pub(crate) const RESTORING_NOTE: &str = "Sends once this thread is restored";

/// What an offline computer's tray row calls it: its own device name.
pub(crate) fn offline_computer_name(state: &crate::state::AppState) -> String {
    state
        .local_device_id
        .as_deref()
        .and_then(|device| state.device_name(device))
        .unwrap_or("This computer")
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_goal_is_readable_until_complete() {
        let mut goal = zuse_protocol::ThreadGoal {
            objective: "  Finish the\n`release`  ".into(),
            status: "active".into(),
            started_at: Some(1_000_000),
            time_used_seconds: None,
        };
        let pill = goal_pill(&goal).unwrap();
        assert!(pill.can_be_readable());
        assert_eq!(pill.full_text().as_ref(), "Goal: Finish the release");
        assert_eq!(goal_meta_label(&goal, 1_125_000).as_deref(), Some("2m 5s"));
        goal.status = "paused".into();
        goal.time_used_seconds = Some(90);
        assert_eq!(
            goal_meta_label(&goal, 9_999_000).as_deref(),
            Some("Paused · 1m 30s")
        );
        goal.status = "blocked".into();
        assert_eq!(
            goal_meta_label(&goal, 9_999_000).as_deref(),
            Some("Blocked · 1m 30s")
        );
        goal.status = "complete".into();
        assert!(goal_pill(&goal).is_none());
    }

    #[test]
    fn send_failure_title_is_not_repeated_in_its_detail() {
        assert_eq!(
            send_failure_detail(
                "Couldn't send: Couldn't send: This computer doesn't have that model."
            ),
            "This computer doesn't have that model."
        );
        assert_eq!(
            send_failure_detail("Provider unavailable"),
            "Provider unavailable"
        );
    }
    /// A computer offline since launch never sent its device list: the tray
    /// names it by its label, never as this computer.
    #[test]
    fn an_offline_computer_is_named_by_its_label() {
        let mut state = crate::state::AppState::new();
        state.local_device_id = Some("studio".into());
        state.computer_label = Some("Studio".into());
        assert_eq!(offline_computer_name(&state), "Studio");
        assert_eq!(
            held_send_note(&offline_computer_name(&state)),
            "Sends when Studio is back"
        );
        state.computer_label = None;
        assert_eq!(offline_computer_name(&state), "This computer");
    }

    #[gpui::test]
    fn an_account_sign_in_never_resumes_a_chat_its_proxy_refused(cx: &mut gpui::TestAppContext) {
        let (_dir, handle) = super::super::tests::composer_focus_window(cx);
        for (chat, options, resumed) in [
            (
                "proxy-chat",
                serde_json::json!({"zuseClaudeConnection": "proxy"}),
                false,
            ),
            ("account-chat", serde_json::json!({}), true),
        ] {
            handle
                .update(cx, |composer, _, cx| {
                    composer.state.update(cx, |state, cx| {
                        state.local_device_id = Some("local".into());
                        state.chats = vec![
                            serde_json::from_value(serde_json::json!({
                                "id": chat, "title": chat, "deviceId": "local", "archived": false,
                                "createdAt": chrono::Utc::now(),
                                "config": {"harness": "claude-code", "model": "claude-haiku-4-5",
                                    "reasoning": null, "modelOptions": options, "sandbox": "read-only"}
                            }))
                            .unwrap(),
                        ];
                        state.selected_chat = Some(chat.into());
                        state.transcript = vec![
                            entry("ask", MessageRole::User, vec![text("Hello")]),
                            entry(
                                "reply",
                                MessageRole::Assistant,
                                vec![error("Not logged in · Please run /login")],
                            ),
                        ];
                        cx.notify();
                    });
                })
                .unwrap();
            cx.update(|cx| {
                cx.set_global(crate::settings::accounts::SignInLanded {
                    harness: Some(HarnessId::ClaudeCode),
                    target_device: None,
                })
            });
            cx.run_until_parked();
            handle
                .read_with(cx, |composer, _| {
                    let carried_on = !composer.tray.signed_in_errors.is_empty()
                        || !composer.tray.dismissed_errors.is_empty();
                    assert_eq!(carried_on, resumed, "{chat}");
                })
                .unwrap();
        }
    }

    #[gpui::test]
    fn usage_recovery_schedules_once_and_keeps_the_engine_reply(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let (_dir, handle) = super::super::tests::composer_focus_window(cx);
        let (out, mut requests) = tokio::sync::mpsc::channel::<String>(64);
        let (replies, inbound) = tokio::sync::mpsc::channel::<String>(64);
        handle
            .update(cx, |composer, _, cx| {
                composer.state.update(cx, |state, _| {
                    state.set_test_engine(crate::state::EngineHandle::from_test_client(
                        zuse_rpc::RpcClient::new(out, inbound),
                    ));
                    state.selected_chat = Some("limited".into());
                    state.transcript = vec![entry(
                        "reply",
                        MessageRole::Assistant,
                        vec![error("Limit reached")],
                    )];
                });
                composer.watch_usage_recovery("limited", "reply#e", cx);
                composer.change_usage_recovery("limited", Some(true), cx);
                composer.change_usage_recovery("limited", Some(true), cx);
            })
            .unwrap();
        cx.run_until_parked();
        let mut sets = Vec::new();
        let mut account_lists = Vec::new();
        while let Ok(frame) = requests.try_recv() {
            let frame: zuse_rpc::ClientFrame = serde_json::from_str(&frame).unwrap();
            match frame.method.as_deref() {
                Some(methods::SET_USAGE_RESUME) => sets.push(frame),
                Some(methods::LIST_AGENT_ACCOUNTS) => account_lists.push(frame.params),
                _ => {}
            }
        }
        // The usage ring fills at once, from what the computer counted.
        assert_eq!(account_lists, [serde_json::json!({"forceUsage": false})]);
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].params["chatId"], "limited");
        assert_eq!(sets[0].params["enabled"], true);
        replies.try_send(serde_json::json!({"id": sets[0].id, "ok": {"enabled": false, "pending": {"enabled": true, "resetsAt": 9000}}}).to_string()).unwrap();
        runtime.block_on(async {
            tokio::task::yield_now().await;
        });
        cx.run_until_parked();
        handle
            .read_with(cx, |composer, _| {
                let recovery = composer.tray.usage_recovery.as_ref().unwrap();
                assert!(!recovery.busy);
                assert!(recovery.status.pending.as_ref().unwrap().enabled);
                assert_eq!(
                    recovery.status.pending.as_ref().unwrap().resets_at,
                    Some(9000)
                );
            })
            .unwrap();
    }

    #[test]
    fn interrupted_actions_are_not_connection_retries() {
        let ack =
            "Tool zuse_intern_acknowledge has an unknown outcome. Inspect it before retrying.";
        assert_eq!(classify_provider_error(ack), ProviderErrorKind::Generic);
        assert!(interrupted_intern_action(ack));
        let command = ack.replace("acknowledge", "command");
        assert!(interrupted_intern_action(&command));
        assert!(!interrupted_intern_action(
            &ack.replace("zuse_intern_acknowledge", "shell")
        ));
        assert_eq!(interrupted_tool(&command), Some("zuse_intern_command"));
        assert_eq!(
            classify_provider_error("Retrying connection"),
            ProviderErrorKind::Reconnecting
        );
        assert_eq!(
            classify_provider_error("working directory not found: /tmp/deleted-worktree"),
            ProviderErrorKind::MissingWorkingDirectory
        );
    }

    #[test]
    fn quota_refusal_is_presented_as_a_limit_without_hiding_real_refusals() {
        let notice = "Usage Limit Reached\nYou have reached your current quota for this period. Your limit will reset in 2 hours, 31 minutes.";
        let limited = entry(
            "limited",
            MessageRole::Assistant,
            vec![text(notice), error("The agent refused to continue.")],
        );
        let (_, message) = latest_transcript_error(&[limited]).unwrap();
        assert_eq!(message, "Limit reached");
        assert_eq!(
            classify_provider_error(&message),
            ProviderErrorKind::UsageLimit
        );
        let refusal = entry(
            "refusal",
            MessageRole::Assistant,
            vec![
                text("I cannot do that."),
                error("The agent refused to continue."),
            ],
        );
        assert_eq!(
            latest_transcript_error(&[refusal]).unwrap().1,
            "The agent refused to continue."
        );
    }

    #[test]
    fn reset_time_names_the_day_only_when_it_is_not_today() {
        use chrono::TimeZone;
        let at = |day, hour| {
            chrono::Local
                .with_ymd_and_hms(2026, 12, day, hour, 0, 0)
                .unwrap()
        };
        assert_eq!(reset_time(at(28, 14), at(28, 11)), "2:00 PM");
        assert_eq!(reset_time(at(29, 2), at(28, 23)), "Dec 29, 2:00 AM");
    }

    /// INCIDENT (2026-12-17, Intern 0c664883): a cloud turn ended errored on
    /// its computer ("Model request failed (managed_inference_stream_interrupted)")
    /// while the desktop showed neither a reply nor an error. A cloud chat
    /// whose turn ends errored shows that error above the composer, with
    /// Retry, whatever an older read of its command row still says.
    #[gpui::test]
    fn a_cloud_turn_that_ends_errored_shows_its_error_with_retry(cx: &mut gpui::TestAppContext) {
        const FAILED: &str = "Model request failed (managed_inference_stream_interrupted)";
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let (send, _requests) = tokio::sync::mpsc::channel(16);
        let (replies_tx, replies) = tokio::sync::mpsc::channel(16);
        let send = crate::composer::computers::answering_primary_claims(send, replies_tx);
        let controller =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, replies));
        let state = cx.new(|_| {
            let mut state = crate::state::AppState::new();
            state.apply_cloud_account(serde_json::json!({"user":{"id":"owner"},"orgId":null}));
            state.selected_chat = Some("session".into());
            state
        });
        let composer = cx.new(|cx| Composer::new(state.clone(), cx));
        composer.update(cx, |c, cx| {
            c.set_cloud_task(
                crate::state::CloudTarget {
                    controller: controller.into(),
                    subject: "owner".into(),
                    organization: None,
                    workspace: "task".into(),
                    initial_session: "session".into(),
                },
                serde_json::json!({"agent":"zuse","model":"managed/aion-3.0-mini","runtimeMode":"full-access"}),
                cx,
            );
        });
        // The turn as the computer's engine writes it: the user's message,
        // then the reply segment finished with the error part.
        let mut reply = entry("reply", MessageRole::Assistant, vec![error(FAILED)]);
        reply.status = Some(zuse_doc::MessageStatus::Complete);
        state.update(cx, |state, _| {
            state.apply_transcript(vec![
                entry(
                    "turn-message",
                    MessageRole::User,
                    vec![text("Introduce yourself")],
                ),
                reply,
            ]);
            let now = chrono::Utc::now();
            state.apply_sessions(vec![
                serde_json::from_value(serde_json::json!({
                    "chatId": "session", "deviceId": "runtime", "status": "errored",
                    "startedAt": now, "updatedAt": now,
                }))
                .unwrap(),
            ]);
        });
        // Without a record (an Intern's own first turn) and with a stale
        // started one (a change the server never got).
        for records in [
            serde_json::json!([]),
            serde_json::json!([{"messageId":"turn-message","sessionId":"session",
                "state":"started","attempt":1,"revision":1,"acceptedAt":1,
                "input":{"text":"Introduce yourself"}}]),
        ] {
            composer.update(cx, |c, cx| {
                c.set_cloud_records(serde_json::from_value(records.clone()).unwrap());
                assert!(!c.run_live(cx), "the errored turn is over: {records}");
                let (_, error) = c.provider_rows(&Theme::default(), cx);
                let error = error.expect("the turn's error is on screen");
                assert_eq!(error.id().as_ref(), "tray-provider-error");
                assert!(error.full_text().contains(FAILED), "{}", error.full_text());
                assert_eq!(error.actions.len(), 3, "Retry, Copy details and Dismiss");
            });
        }
        composer.update(cx, |c, _| c.cloud.task = None);
    }

    fn entry(id: &str, role: MessageRole, parts: Vec<MessagePart>) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.into(),
            role,
            parts,
            created_at: 0,
            device_id: "d".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        }
    }

    fn error(message: &str) -> MessagePart {
        MessagePart::Error {
            id: "e".into(),
            message: message.into(),
        }
    }

    fn text(text: &str) -> MessagePart {
        MessagePart::Text {
            id: "t".into(),
            text: text.into(),
        }
    }
}
