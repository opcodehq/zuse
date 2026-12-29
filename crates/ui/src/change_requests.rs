//! In-memory checkout change-request state for desktop views.
//!
//! The workspace document remains the source of truth for chats and projects;
//! pull-request metadata is host-local, short-lived capability state and is
//! deliberately never written back into a synced document.

use crate::tooltip::TooltipExt as _;
use std::collections::{HashMap, HashSet};

use gpui::{AnyElement, Context, Render, SharedString, Window, div, prelude::*, px};
use zuse_protocol::{
    ChangeRequestListItem, ChangeRequestState, ChangeRequestSummary, Chat,
    CheckoutChangeRequestStatus, Space,
};
use zuse_viewport::privacy::SensitiveText;

use crate::theme::Theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChangeRequestBadgeTone {
    Open,
    Draft,
    Merged,
    Closed,
}

impl ChangeRequestBadgeTone {
    pub fn color(self, theme: &Theme) -> gpui::Hsla {
        match self {
            Self::Open => theme.success,
            Self::Draft => theme.text_muted,
            // The conventional merged purple, deepened on light surfaces.
            Self::Merged => theme.merged(),
            Self::Closed => theme.danger,
        }
    }

    /// The state's glyph: open, draft and closed pull requests, or the merge.
    pub fn glyph(self) -> &'static str {
        match self {
            Self::Open => crate::icons::PULL_REQUEST,
            Self::Draft => crate::icons::PULL_REQUEST_DRAFT,
            Self::Merged => crate::icons::GIT_MERGE,
            Self::Closed => crate::icons::PULL_REQUEST_CLOSED,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChangeRequestBadgeModel {
    pub number: SharedString,
    pub state_label: &'static str,
    pub title: SharedString,
    pub tone: ChangeRequestBadgeTone,
}

impl ChangeRequestBadgeModel {
    pub fn from_summary(summary: &ChangeRequestSummary) -> Self {
        Self::from_fields(
            summary.number,
            &summary.title,
            summary.state,
            summary.is_draft,
        )
    }

    fn from_fields(number: u64, title: &str, state: ChangeRequestState, draft: bool) -> Self {
        let (state_label, tone) = match state {
            ChangeRequestState::Open if draft => ("Draft", ChangeRequestBadgeTone::Draft),
            ChangeRequestState::Open => ("Open", ChangeRequestBadgeTone::Open),
            ChangeRequestState::Merged => ("Merged", ChangeRequestBadgeTone::Merged),
            ChangeRequestState::Closed => ("Closed", ChangeRequestBadgeTone::Closed),
        };
        Self {
            number: number.to_string().into(),
            state_label,
            title: title.replace(['\r', '\n'], " ").into(),
            tone,
        }
    }
}

pub(crate) struct ChangeRequestTooltip {
    model: ChangeRequestBadgeModel,
    compact: bool,
}

impl Render for ChangeRequestTooltip {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx);
        let card = crate::tooltip::surface(theme)
            .max_w(px(crate::tooltip::MAX_WIDTH))
            .flex()
            .flex_col()
            .gap(px(3.0))
            .py(px(4.5))
            .when(self.compact, |card| {
                card.max_w(px(224.0))
                    .py(px(3.0))
                    .gap(px(0.0))
                    .line_height(px(15.0))
            })
            .rounded(px(6.0))
            .border_1()
            .border_color(theme.border_strong)
            .bg(crate::popover::surface_bg(theme))
            .when(!theme.is_frost(), |el| el.shadow_md())
            .child(
                div()
                    .text_size(px(crate::tooltip::TEXT_SIZE))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(self.model.tone.color(theme))
                    .child(SharedString::from(format!(
                        "PR #{} · {}",
                        self.model.number, self.model.state_label
                    ))),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .whitespace_nowrap()
                    .text_size(px(crate::tooltip::TEXT_SIZE))
                    .text_color(theme.text_muted)
                    .child(SensitiveText::new(self.model.title.clone())),
            );
        crate::tooltip::frost(card)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChangeRequestBadgeSurface {
    Sidebar,
    /// Chromeless glyph + number inside a sidebar row's metadata line.
    SidebarInline,
    Composer,
}

/// A session's sidebar glyph and tone. Each pull request stage has its own
/// shape as well as its own color, so state doesn't rest on hue alone.
pub(crate) fn branch_state_glyph(
    summary: Option<&ChangeRequestSummary>,
    theme: &Theme,
) -> (&'static str, gpui::Hsla) {
    use zuse_protocol::ChangeRequestReviewDecision as Review;
    let Some(summary) = summary else {
        return (crate::icons::GIT_STATE_BRANCH, theme.text_muted);
    };
    match summary.state {
        ChangeRequestState::Merged => (
            crate::icons::GIT_STATE_MERGED,
            ChangeRequestBadgeTone::Merged.color(theme),
        ),
        ChangeRequestState::Closed => (
            crate::icons::GIT_STATE_CLOSED,
            ChangeRequestBadgeTone::Closed.color(theme),
        ),
        ChangeRequestState::Open if summary.is_draft => {
            (crate::icons::GIT_STATE_DRAFT, theme.text_muted)
        }
        ChangeRequestState::Open => match summary.review_decision {
            Review::ReviewRequired | Review::ChangesRequested => {
                (crate::icons::GIT_STATE_REVIEW, theme.warning)
            }
            Review::Approved | Review::Unknown => (
                crate::icons::GIT_STATE_OPEN,
                ChangeRequestBadgeTone::Open.color(theme),
            ),
        },
    }
}

pub(crate) fn unavailable_badge(id: SharedString, error: String, theme: &Theme) -> AnyElement {
    div()
        .id(id)
        .flex_none()
        .text_color(theme.warning)
        .aria_label(format!("PR status unavailable: {error}"))
        .tip(format!("Could not refresh PR status. {error}"))
        .child(crate::icons::icon(crate::icons::ALERT_CIRCLE).size(px(12.0)))
        .into_any_element()
}

pub(crate) fn pull_request_badge(
    id: SharedString,
    summary: ChangeRequestSummary,
    surface: ChangeRequestBadgeSurface,
    device: Option<String>,
    theme: &Theme,
) -> AnyElement {
    pull_request_badge_with_query(id, summary, surface, None, device, theme)
}

pub(crate) fn pull_request_badge_with_query(
    id: SharedString,
    summary: ChangeRequestSummary,
    surface: ChangeRequestBadgeSurface,
    query: Option<&str>,
    device: Option<String>,
    theme: &Theme,
) -> AnyElement {
    render_pull_request_badge(id, summary, surface, query, true, device, theme)
}

/// The same badge geometry without hover, tooltip, or click behavior in drag previews.
pub(crate) fn pull_request_badge_preview(
    id: SharedString,
    summary: ChangeRequestSummary,
    surface: ChangeRequestBadgeSurface,
    theme: &Theme,
) -> AnyElement {
    render_pull_request_badge(id, summary, surface, None, false, None, theme)
}

fn render_pull_request_badge(
    id: SharedString,
    summary: ChangeRequestSummary,
    surface: ChangeRequestBadgeSurface,
    query: Option<&str>,
    interactive: bool,
    device: Option<String>,
    theme: &Theme,
) -> AnyElement {
    let model = ChangeRequestBadgeModel::from_summary(&summary);
    render_badge_model(
        id,
        model,
        summary.url,
        surface,
        query,
        interactive,
        device,
        theme,
    )
}

/// A Threads view row's pull request: the state glyph in its tone, then the
/// number and state word in the row's quiet metadata tone ("#412 Open").
/// Clicking opens the pull request; the tooltip carries its title.
pub(crate) fn pull_request_state_inline(
    id: SharedString,
    summary: ChangeRequestSummary,
    interactive: bool,
    device: Option<String>,
    muted: gpui::Hsla,
    theme: &Theme,
) -> AnyElement {
    let model = ChangeRequestBadgeModel::from_summary(&summary);
    let color = model.tone.color(theme);
    let tooltip_model = model.clone();
    let accessible_label = format!(
        "Pull request {} {}: {}",
        model.number, model.state_label, model.title
    );
    let url = summary.url;
    div()
        .id(id)
        // The project name gives way first; the state stays whole.
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .whitespace_nowrap()
        .text_color(muted)
        .when(interactive, |el| {
            el.role(gpui::Role::Link)
                .aria_label(accessible_label)
                .tab_index(0)
                .focus_visible(|style| style.border_2().border_color(theme.accent))
                .cursor_pointer()
                .hover(move |style| style.text_color(color))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    crate::pull_request_detail::open_on_device(&url, device.clone(), window, cx);
                })
                .anchored_tooltip(crate::tooltip::Placement::Below, move |_, cx| {
                    cx.new(|_| ChangeRequestTooltip {
                        model: tooltip_model.clone(),
                        compact: true,
                    })
                    .into()
                })
                .tooltip_show_delay(std::time::Duration::from_millis(350))
        })
        // The glyph's tone carries the state (open, draft, merged, closed);
        // the word lives in the tooltip and the accessible label.
        .child(
            crate::icons::icon(model.tone.glyph())
                .size(px(13.0))
                .flex_none()
                .text_color(color),
        )
        .child(
            div()
                .flex_none()
                .child(SharedString::from(format!("#{}", model.number))),
        )
        .into_any_element()
}

/// Listing surfaces use the exact sidebar badge renderer without inventing
/// checkout refs. Inert: the row around it already opens the pull request.
pub(crate) fn pull_request_list_badge(
    id: SharedString,
    item: &ChangeRequestListItem,
    theme: &Theme,
) -> AnyElement {
    render_badge_model(
        id,
        ChangeRequestBadgeModel::from_fields(item.number, &item.title, item.state, item.is_draft),
        item.url.clone(),
        ChangeRequestBadgeSurface::Sidebar,
        None,
        false,
        None,
        theme,
    )
}

fn render_badge_model(
    id: SharedString,
    model: ChangeRequestBadgeModel,
    url: String,
    surface: ChangeRequestBadgeSurface,
    query: Option<&str>,
    interactive: bool,
    device: Option<String>,
    theme: &Theme,
) -> AnyElement {
    let color = model.tone.color(theme);
    let tooltip_model = model.clone();
    let composer = surface == ChangeRequestBadgeSurface::Composer;
    let inline = surface == ChangeRequestBadgeSurface::SidebarInline;
    let accessible_label = format!(
        "{} pull request #{}: {}",
        model.state_label, model.number, model.title
    );

    div()
        .id(id)
        .h(px(if composer { 20.0 } else { 16.0 }))
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(if composer { 5.0 } else { 3.0 }))
        .px(px(if composer {
            7.0
        } else if inline {
            2.0
        } else {
            4.0
        }))
        .rounded(px(if composer { 6.0 } else { 4.0 }))
        .bg(color.opacity(if inline { 0.0 } else { 0.08 }))
        .text_size(px(if composer { 11.0 } else { 10.0 }))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(color.opacity(0.85))
        .when(interactive, |el| {
            el.role(gpui::Role::Link)
                .aria_label(accessible_label)
                .tab_index(0)
                .focus_visible(|style| style.border_2().border_color(theme.accent))
                .cursor_pointer()
                .hover(move |style| style.bg(color.opacity(0.16)).text_color(color))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    crate::pull_request_detail::open_on_device(&url, device.clone(), window, cx);
                })
                .anchored_tooltip(crate::tooltip::Placement::Below, move |_, cx| {
                    cx.new(|_| ChangeRequestTooltip {
                        model: tooltip_model.clone(),
                        compact: false,
                    })
                    .into()
                })
                .tooltip_show_delay(std::time::Duration::from_millis(350))
        })
        .child(
            crate::icons::icon(model.tone.glyph())
                .size(px(if composer { 11.0 } else { 10.0 }))
                .flex_none()
                .text_color(color.opacity(0.85)),
        )
        // Monospace digits give the badge a stable tabular width as PR numbers change.
        .child(
            div()
                .font_family(theme.font_mono.clone())
                .child(crate::popover::search_highlight(
                    format!("#{}", model.number).into(),
                    query,
                    theme,
                )),
        )
        .into_any_element()
}

/// One host-side checkout watch. Multiple chats can share this target.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct ChangeRequestWatchKey {
    pub device_id: String,
    pub cwd: String,
    pub branch: String,
    pub checkout_id: Option<String>,
}

#[derive(Debug, Default)]
pub(crate) struct ChangeRequestClientState {
    snapshots: HashMap<ChangeRequestWatchKey, CheckoutChangeRequestStatus>,
    /// The engine version that rejected this versioned capability. A device
    /// update publishes its running version, so a host upgrade invalidates this
    /// negative cache without polling older hosts.
    unsupported_devices: HashMap<String, Option<String>>,
}

impl ChangeRequestClientState {
    pub fn is_supported(&self, device_id: &str) -> bool {
        !self.unsupported_devices.contains_key(device_id)
    }

    pub fn mark_unsupported(&mut self, device_id: String, engine_version: Option<String>) {
        self.unsupported_devices
            .insert(device_id.clone(), engine_version);
        self.snapshots.retain(|key, _| key.device_id != device_id);
    }

    /// Forget a version-skew rejection after the host advertises a different
    /// engine version. `UnknownMethod` describes one running engine, not the
    /// device permanently.
    pub fn clear_unsupported_on_version_change(
        &mut self,
        device_id: &str,
        engine_version: Option<&str>,
    ) -> bool {
        let Some(unsupported_version) = self.unsupported_devices.get(device_id) else {
            return false;
        };
        if unsupported_version.as_deref() == engine_version {
            return false;
        }
        self.unsupported_devices.remove(device_id);
        true
    }

    /// Returns whether the frame changes what any row can render. Snapshots
    /// only surface through their `change_request` (re-validated against the
    /// identity fields), so a first "no PR" frame or a bare `updated_at` bump
    /// stores silently.
    pub fn store(
        &mut self,
        key: ChangeRequestWatchKey,
        snapshot: CheckoutChangeRequestStatus,
    ) -> bool {
        fn visible(
            snapshot: &CheckoutChangeRequestStatus,
        ) -> Option<(&str, &str, &str, &str, &ChangeRequestSummary)> {
            snapshot.change_request.as_ref().map(|summary| {
                (
                    snapshot.device_id.as_str(),
                    snapshot.cwd.as_str(),
                    snapshot.branch.as_str(),
                    snapshot.checkout_id.as_str(),
                    summary,
                )
            })
        }
        let changed = self.snapshots.get(&key).and_then(visible) != visible(&snapshot)
            || self.snapshots.get(&key).and_then(|s| s.error.as_ref()) != snapshot.error.as_ref();
        // A new frame replaces the old branch/checkout context for this path.
        // Rendering validates the complete identity again before exposing it.
        self.snapshots.insert(key, snapshot);
        changed
    }

    pub(crate) fn error_for_chat(&self, chat: &Chat, spaces: &[Space]) -> Option<&str> {
        snapshot_for_chat(chat, spaces, self.snapshots.values())
            .and_then(|snapshot| snapshot.error.as_deref())
    }

    pub fn retain_targets(&mut self, targets: &HashSet<ChangeRequestWatchKey>) {
        self.snapshots.retain(|key, _| targets.contains(key));
    }

    pub fn change_request_for_chat<'a>(
        &'a self,
        chat: &Chat,
        spaces: &[Space],
    ) -> Option<&'a ChangeRequestSummary> {
        change_request_for_chat(chat, spaces, self.snapshots.values())
    }
}

/// Active, fully identified checkouts that need host-side PR resolution.
pub(crate) fn desired_watch_targets(
    chats: &[Chat],
    _spaces: &[Space],
    is_unsupported: impl Fn(&str) -> bool,
) -> HashSet<ChangeRequestWatchKey> {
    chats
        .iter()
        .filter(|chat| !chat.archived)
        .filter(|chat| !is_unsupported(&chat.device_id))
        .filter_map(watch_target)
        .collect()
}

/// The checkout a chat's pull request resolves from: its conversation-owned
/// source context, when that names a branch.
pub(crate) fn watch_target(chat: &Chat) -> Option<ChangeRequestWatchKey> {
    let source = chat.source_context.as_ref()?;
    if source.branch.trim().is_empty() {
        return None;
    }
    Some(ChangeRequestWatchKey {
        device_id: chat.device_id.clone(),
        cwd: source.repo_root.clone(),
        branch: source.branch.clone(),
        checkout_id: Some(source.checkout_id.clone()),
    })
}

pub(crate) fn watch_params(
    target: &ChangeRequestWatchKey,
    local_device_id: Option<&str>,
) -> serde_json::Value {
    let mut params = serde_json::json!({
        "cwd": target.cwd,
        "branch": target.branch,
    });
    if local_device_id != Some(target.device_id.as_str())
        && let Some(object) = params.as_object_mut()
    {
        object.insert(
            "targetDeviceId".into(),
            serde_json::Value::String(target.device_id.clone()),
        );
    }
    params
}

/// Resolve a snapshot for a row without trusting the cache key alone.
///
/// Only conversation-owned source context is trusted. Legacy scalar metadata
/// cannot prove that a worktree has not switched branches since it was written.
pub fn change_request_for_chat<'a>(
    chat: &Chat,
    spaces: &[Space],
    snapshots: impl IntoIterator<Item = &'a CheckoutChangeRequestStatus>,
) -> Option<&'a ChangeRequestSummary> {
    snapshot_for_chat(chat, spaces, snapshots).and_then(|snapshot| snapshot.change_request.as_ref())
}

fn snapshot_for_chat<'a>(
    chat: &Chat,
    spaces: &[Space],
    snapshots: impl IntoIterator<Item = &'a CheckoutChangeRequestStatus>,
) -> Option<&'a CheckoutChangeRequestStatus> {
    let branch = conversation_branch(chat, spaces)?.trim();
    if branch.is_empty() {
        return None;
    }
    let source = chat.source_context.as_ref()?;
    let cwd = source.repo_root.as_str();
    let checkout_id = chat
        .source_context
        .as_ref()
        .map(|source| source.checkout_id.as_str())
        .or(chat.checkout_id.as_deref());

    snapshots.into_iter().find(|snapshot| {
        snapshot.device_id == chat.device_id
            && snapshot.cwd == cwd
            && snapshot.branch == branch
            && checkout_id.is_none_or(|checkout_id| {
                !snapshot.checkout_id.is_empty() && snapshot.checkout_id == checkout_id
            })
    })
}

/// Branch metadata safe to render for this conversation. Pre-source-context
/// rows are intentionally rejected: their scalar branch may describe an old
/// state of either a shared checkout or a worktree.
pub(crate) fn conversation_branch<'a>(chat: &'a Chat, _spaces: &'a [Space]) -> Option<&'a str> {
    chat.source_context
        .as_ref()
        .map(|source| source.branch.as_str())
        .filter(|branch| !branch.trim().is_empty())
}
