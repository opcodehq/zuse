//! The Summary tab: the title, status/checks/branch/reviews facts, then quiet
//! sections for the description, checks, feedback and folded agent tools.
use super::*;
use crate::localization::message as tr;
use zuse_i18n::messages as msg;

/// Width of the property rows' label column (icon and name).
pub(super) const PROPERTY_LABEL: f32 = 112.0;
const PROPERTY_HEIGHT: f32 = 28.0;
/// A description this long starts clamped behind Show more.
const DESCRIPTION_LONG_BYTES: usize = 360;
const DESCRIPTION_LONG_LINES: usize = 8;
const DESCRIPTION_CLAMP: f32 = 132.0;
/// Feedback rows shown before View all.
const FEEDBACK_PREVIEW: usize = 5;

/// What the header knows, from the loaded details or the board's row.
pub(super) struct HeaderFacts {
    pub title: String,
    /// The short reference after the author, e.g. "zuse#591".
    pub reference: Option<String>,
    pub author: String,
    pub author_avatar_url: Option<String>,
    /// Already phrased, e.g. "updated 3 days ago".
    pub age: Option<String>,
    /// (shown, copied): the short command and the one that names the repo.
    pub checkout: Option<(String, String)>,
    /// (base, head) branch names.
    pub refs: Option<(String, String)>,
    /// (files, additions, deletions); files may be unknown for a preview.
    pub changes: Option<(Option<usize>, u64, u64)>,
}

/// How a merge from the header's menu goes through.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MergeMenu {
    Closed,
    /// Merge right away, once GitHub's requirements are met.
    Now,
    /// Arm auto-merge for when checks pass.
    WhenReady,
    /// Ask GitHub to merge before checks pass.
    Anyway,
}

/// The lifecycle state's glyph, tint and word.
pub(super) fn state_style(
    state: &str,
    draft: bool,
    theme: &Theme,
) -> (&'static str, gpui::Hsla, &'static str) {
    let state = if draft && state.eq_ignore_ascii_case("open") {
        "DRAFT"
    } else {
        state
    };
    match state.to_ascii_uppercase().as_str() {
        "MERGED" => (crate::icons::GIT_MERGE, theme.syntax.keyword, "Merged"),
        "CLOSED" => (crate::icons::PULL_REQUEST_CLOSED, theme.danger, "Closed"),
        "DRAFT" => (crate::icons::PULL_REQUEST_DRAFT, theme.text_muted, "Draft"),
        _ => (crate::icons::PULL_REQUEST, theme.success, "Open"),
    }
}

/// The lifecycle state as a tinted glyph, beside the number in the toolbar.
pub(super) fn state_mark(state: &str, draft: bool, theme: &Theme) -> AnyElement {
    let (glyph, color, label) = state_style(state, draft, theme);
    div()
        .id("pr-state")
        .debug_selector(|| "pr-state".into())
        .flex_none()
        .tip(label)
        .child(
            crate::icons::icon(glyph)
                .size(px(13.0))
                .flex_none()
                .text_color(color),
        )
        .into_any_element()
}

/// The repository and number after the author, like "zuse#591".
pub(super) fn short_reference(url: &str, number: u64) -> String {
    let repository = url
        .strip_prefix("https://github.com/")
        .and_then(|path| path.split('/').nth(1))
        .filter(|repository| !repository.is_empty());
    match repository {
        Some(repository) => format!("{repository}#{number}"),
        None => format!("#{number}"),
    }
}

/// The page's headline, wrapping rather than truncating.
fn page_title(title: String, theme: &Theme) -> gpui::Div {
    div().min_w_0().child(
        div()
            .id("pr-detail-title")
            .debug_selector(|| "pr-detail-title".into())
            .min_w_0()
            .text_size(crate::typography::ui_rems(24.0))
            .line_height(crate::typography::ui_rems(32.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text_strong)
            .child(title),
    )
}

/// Title, byline with the checkout command, refs with the change totals,
/// then a hairline. Shared by the loaded page and its placeholder.
pub(super) fn detail_header(
    facts: HeaderFacts,
    theme: &Theme,
    cx: &gpui::App,
) -> gpui::Stateful<gpui::Div> {
    let HeaderFacts {
        title,
        reference,
        author,
        author_avatar_url,
        age,
        checkout,
        refs,
        changes,
    } = facts;
    let muted_mono = |text: String| {
        div()
            .min_w_0()
            .truncate()
            .font_family(theme.font_mono.clone())
            .text_size(crate::typography::text_xs())
            .text_color(theme.text_muted)
            .child(text)
    };
    // Wraps the checkout command under the author when both don't fit.
    let byline = div()
        .min_w_0()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x(px(12.0))
        .gap_y(px(4.0))
        .child(
            div()
                .flex_grow(1.0)
                .max_w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(super::super::pull_request_media::avatar_with_url(
                    &author,
                    author_avatar_url.as_deref(),
                    "pr-author".into(),
                    18.0,
                    theme,
                ))
                .child(
                    div()
                        .flex_none()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .child(if author.is_empty() {
                            "Deleted account".to_owned()
                        } else {
                            author
                        }),
                )
                .when_some(reference, |el, reference| {
                    el.child(div().flex_none().text_color(theme.text_faint).child("·"))
                        .child(
                            div()
                                .flex_none()
                                .text_color(theme.text_muted)
                                .child(reference),
                        )
                })
                .when_some(age, |el, age| {
                    el.child(div().flex_none().text_color(theme.text_faint).child("·"))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(theme.text_muted)
                                .child(age),
                        )
                }),
        );
    let refs_line = (refs.is_some() || changes.is_some()).then(|| {
        div()
            .min_w_0()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when_some(refs, |el, (base, head)| {
                        el.child(muted_mono(base).flex_none().max_w(gpui::relative(0.4)))
                            .child(
                                crate::icons::icon(crate::icons::ARROW_LEFT)
                                    .size(px(12.0))
                                    .flex_none()
                                    .text_color(theme.text_faint),
                            )
                            .child(match checkout {
                                // The head branch copies its checkout command.
                                Some((shown, copied)) => muted_mono(head)
                                    .id("pr-copy-checkout")
                                    .debug_selector(|| "pr-copy-checkout".into())
                                    .role(gpui::Role::Button)
                                    .aria_label(crate::localization::message(
                                        cx,
                                        zuse_i18n::messages::native::copy_checkout,
                                    ))
                                    .tab_index(0)
                                    .rounded(px(4.0))
                                    .cursor_pointer()
                                    .hover(|style| {
                                        style.text_color(theme.text).bg(theme.glass_hover())
                                    })
                                    .tip(format!("Copy {shown}"))
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                            copied.clone(),
                                        ));
                                    })
                                    .into_any_element(),
                                None => muted_mono(head).into_any_element(),
                            })
                    }),
            )
            .when_some(changes, |el, (files, additions, deletions)| {
                el.child(
                    div()
                        .id("pr-header-changes")
                        .debug_selector(|| "pr-header-changes".into())
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .when_some(files, |el, files| {
                            el.child(
                                crate::icons::icon(crate::icons::DOCUMENT)
                                    .size(px(13.0))
                                    .flex_none()
                                    .text_color(theme.text_muted),
                            )
                            .child(format!(
                                "{files} {}",
                                if files == 1 { "file" } else { "files" }
                            ))
                        })
                        .child(super::code::counts(additions, deletions, 12.0, theme)),
                )
            })
    });
    div()
        .id("pr-detail-header")
        .debug_selector(|| "pr-detail-header".into())
        .min_w_0()
        .flex()
        .flex_col()
        .child(div().px(px(8.0)).child(page_title(title, theme)))
        .child(
            div()
                .id("pr-detail-meta")
                .debug_selector(|| "pr-detail-meta".into())
                .flex_none()
                .mt(px(6.0))
                .px(px(8.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .text_size(crate::typography::text_xs())
                .child(byline)
                .children(refs_line),
        )
}

/// One property: a muted icon and name in a fixed column, the value after.
/// Values wrap within their own column, so labels stay aligned.
pub(crate) fn property_row(
    id: &str,
    glyph: &'static str,
    label: &str,
    content: impl IntoElement,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let id = format!("pr-property-{id}");
    div()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id.clone())
        .min_w_0()
        .flex()
        .items_start()
        .gap(px(12.0))
        .child(
            div()
                .w(px(PROPERTY_LABEL))
                .h(px(PROPERTY_HEIGHT))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(crate::typography::text_xs())
                .text_color(theme.text_muted)
                .child(
                    crate::icons::icon(glyph)
                        .size(px(13.0))
                        .flex_none()
                        .text_color(theme.text_faint),
                )
                .child(div().min_w_0().truncate().child(label.to_owned())),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .min_h(px(PROPERTY_HEIGHT))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .text_size(crate::typography::text_xs())
                .child(content),
        )
}

/// The checks rollup as one line: a terminal loader while anything runs,
/// otherwise the settled mark, then the counts.
fn checks_summary(detail: &ChangeRequestDetail, theme: &Theme) -> gpui::Div {
    let state = Facts::from_detail(detail).assess().ci.state;
    let statuses: Vec<String> = detail
        .status_check_rollup
        .iter()
        .map(check_status)
        .collect();
    let total = statuses.len();
    let passed = statuses
        .iter()
        .filter(|status| matches!(status.as_str(), "SUCCESS" | "NEUTRAL" | "SKIPPED"))
        .count();
    let failed = statuses
        .iter()
        .filter(|status| check_failed(status))
        .count();
    let pending = total - passed - failed;
    let text = if total == 0 {
        match state {
            CiState::Unknown => "CI unavailable".to_owned(),
            CiState::NoChecks => "No checks reported".to_owned(),
            _ => status_style(ci_status(detail)).0,
        }
    } else if passed == total {
        format!("All {total} passed")
    } else {
        let mut parts = Vec::new();
        if failed > 0 {
            parts.push(format!("{failed} failing"));
        }
        if pending > 0 {
            parts.push(format!("{pending} running"));
        }
        if passed > 0 {
            parts.push(format!("{passed} passed"));
        }
        parts.join(", ")
    };
    let mark = if state == CiState::Pending {
        crate::loaders::retro_loader("pr-checks-running", 13.0, theme.loader_glyph())
    } else {
        let (glyph, color) = match state {
            CiState::Failed => (crate::icons::CLOSE_CIRCLE, theme.danger),
            CiState::Passed => (crate::icons::CHECK, theme.success),
            _ => (crate::icons::INFO_CIRCLE, theme.text_muted),
        };
        crate::icons::icon(glyph)
            .size(px(13.0))
            .flex_none()
            .text_color(color)
            .into_any_element()
    };
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(mark)
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(if state == CiState::Failed {
                    theme.danger
                } else {
                    theme.text
                })
                .child(text),
        )
}

/// The review decision in words and tone, if GitHub reported one.
fn review_decision(raw: &str, theme: &Theme) -> Option<(String, gpui::Hsla)> {
    match raw.to_ascii_uppercase().as_str() {
        "" => None,
        "APPROVED" => Some(("Approved".into(), theme.success)),
        "CHANGES_REQUESTED" => Some(("Changes requested".into(), theme.text)),
        "REVIEW_REQUIRED" => Some(("Awaiting review".into(), theme.text_muted)),
        other => Some((humanize(other), theme.text_muted)),
    }
}

impl PullRequestDetailPage {
    /// Merge, in the pane's header. Choosing a method is the confirmation, with
    /// an optional comment posted once GitHub accepts it. A pull request
    /// GitHub hasn't assessed yet merges like a ready one; a known blocker
    /// dims the methods under its reason, and Enable auto-merge or Force
    /// merge each open their own list of methods.
    pub(super) fn merge_control(
        &self,
        detail: &ChangeRequestDetail,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        use zuse_protocol::{ChangeRequestMergeMethod as Method, ChangeRequestUpdate as Update};
        if !detail.state.eq_ignore_ascii_case("open") {
            return None;
        }
        let busy = self.updating_pr;
        let draft = detail.is_draft;
        let armed = detail
            .auto_merge_request
            .as_ref()
            .map(|request| merge_method_label(&request.merge_method));
        let live = merge_goes_through(detail);
        let blocked = (!live).then(|| merge_blocker(detail));
        let label = if busy {
            "Updating…"
        } else if draft {
            "Ready for review"
        } else if armed.is_some() {
            "Auto-merge on"
        } else {
            "Merge"
        };
        let solid = !busy && (draft || live) && armed.is_none();
        // The solid face is a dither key with a white label; its glyphs
        // match the label rather than the theme's on-solid ink.
        let tint = if solid {
            gpui::white()
        } else if armed.is_some() {
            theme.success
        } else {
            theme.text_muted
        };
        let button = widgets::action_button(
            theme,
            if solid {
                widgets::ActionTone::Solid
            } else {
                widgets::ActionTone::Filled
            },
        )
        .id("pr-primary-merge")
        .debug_selector(|| "pr-primary-merge".into())
        .role(gpui::Role::Button)
        .aria_label(match (blocked, armed) {
            (_, Some(method)) => format!("Auto-merge on, {method} when checks pass"),
            (Some(reason), None) => format!("{label}, blocked: {reason}"),
            (None, None) => label.to_owned(),
        })
        .when(!draft, |el| match (blocked, armed) {
            (_, Some(method)) => el.tip(format!("Merges with {method} when checks pass")),
            (Some(reason), None) => el.tip(format!("Can't merge yet: {reason}")),
            (None, None) => el,
        })
        .tab_index(if busy { -1 } else { 0 })
        .flex_none()
        .min_h(px(26.0))
        .px(px(10.0))
        .py_0()
        .child(
            crate::icons::icon(if armed.is_some() {
                crate::icons::CLOCK_CIRCLE
            } else {
                crate::icons::GIT_MERGE
            })
            .size(px(13.0))
            .text_color(tint),
        )
        .child(label)
        .when(!draft && !busy, |el| {
            el.child(
                crate::icons::icon(crate::icons::ALT_ARROW_DOWN)
                    .size(px(11.0))
                    .text_color(tint),
            )
        })
        .when(busy, |el| el.opacity(0.6).cursor_default())
        .when(!busy, |el| {
            el.on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|page, _, window, cx| {
                    if page.detail.as_ref().is_some_and(|d| d.is_draft) {
                        page.update_pr(Update::MarkReady, cx);
                        return;
                    }
                    page.more_open = false;
                    page.merge_menu = if page.merge_menu == MergeMenu::Closed {
                        // Ready to type the optional comment.
                        window.focus(&page.merge_comment.read(cx).focus_handle(cx), cx);
                        MergeMenu::Now
                    } else {
                        MergeMenu::Closed
                    };
                    cx.notify();
                }))
        });
        let open = self.merge_menu != MergeMenu::Closed && !busy && !draft;
        let menu = open.then(|| {
            let assessment = Facts::from_detail(detail).assess();
            // Waiting or forcing only means something while Merge can't
            // go straight through.
            let can_defer = can_defer_merge(detail) && !live;
            let mode = if can_defer {
                self.merge_menu
            } else {
                MergeMenu::Now
            };
            let waiting = assessment.ci.state == CiState::Pending && assessment.blockers.is_empty();
            // A two-line choice: what it does, then what that means.
            let choice = |id: &'static str,
                          title: &'static str,
                          detail: SharedString,
                          enabled: bool,
                          drills: bool| {
                let row = if enabled {
                    crate::popover::menu_row(theme, false, id)
                } else {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .px(px(8.0))
                        .py(px(6.0))
                        .opacity(0.45)
                };
                row.id(id)
                    .debug_selector(move || id.to_owned())
                    .role(gpui::Role::MenuItem)
                    .aria_label(if enabled {
                        title.to_owned()
                    } else {
                        format!("{title}, unavailable")
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().truncate().child(title))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(crate::typography::text_xs())
                                    .text_color(theme.text_muted)
                                    .child(detail),
                            ),
                    )
                    .when(drills, |el| {
                        el.child(
                            crate::icons::icon(crate::icons::ALT_ARROW_RIGHT)
                                .size(px(11.0))
                                .flex_none()
                                .text_color(theme.text_muted),
                        )
                    })
            };
            let label_row = |text: SharedString, loader: bool| {
                div()
                    .px(px(8.0))
                    .pt(px(4.0))
                    .pb(px(2.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .when(loader, |el| {
                        el.child(crate::loaders::retro_loader(
                            "pr-merge-waiting",
                            12.0,
                            theme.loader_glyph(),
                        ))
                    })
                    .child(text)
            };
            let methods: Vec<AnyElement> = [
                (
                    "pr-merge-squash",
                    "Squash and merge",
                    "Combine all commits",
                    Method::Squash,
                ),
                (
                    "pr-merge-commit",
                    "Merge commit",
                    "Preserve commit history",
                    Method::Merge,
                ),
                (
                    "pr-merge-rebase",
                    "Rebase and merge",
                    "Reapply all commits",
                    Method::Rebase,
                ),
            ]
            .into_iter()
            .map(|(id, title, about, method)| {
                let enabled = live || mode != MergeMenu::Now;
                choice(id, title, about.into(), enabled, false)
                    .when(enabled, |el| {
                        el.on_click(cx.listener(move |page, _, _, cx| {
                            let update = if mode == MergeMenu::WhenReady {
                                Update::EnableAutoMerge { method }
                            } else {
                                Update::Merge { method }
                            };
                            page.submit_merge(update, cx)
                        }))
                    })
                    .into_any_element()
            })
            .collect();
            let mut body: Vec<AnyElement> = Vec::new();
            let mut footer: Vec<AnyElement> = Vec::new();
            match mode {
                MergeMenu::WhenReady | MergeMenu::Anyway => {
                    let (title, about) = if mode == MergeMenu::WhenReady {
                        (
                            "Enable auto-merge",
                            "Merges once checks pass and GitHub's requirements are met.",
                        )
                    } else {
                        (
                            "Force merge",
                            "Asks GitHub to merge now. Branch protection still applies.",
                        )
                    };
                    body.push(
                        crate::popover::menu_row(theme, false, "pr-merge-back")
                            .id("pr-merge-back")
                            .debug_selector(|| "pr-merge-back".into())
                            .role(gpui::Role::Button)
                            .aria_label(format!("Back from {title}"))
                            .gap(px(6.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(
                                crate::icons::icon(crate::icons::ALT_ARROW_LEFT)
                                    .size(px(11.0))
                                    .flex_none()
                                    .text_color(theme.text_muted),
                            )
                            .child(title)
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.merge_menu = MergeMenu::Now;
                                cx.notify();
                            }))
                            .into_any_element(),
                    );
                    body.push(
                        div()
                            .px(px(8.0))
                            .pb(px(4.0))
                            .text_size(crate::typography::text_xs())
                            .text_color(theme.text_muted)
                            .child(about)
                            .into_any_element(),
                    );
                    body.extend(methods);
                }
                _ => {
                    body.push(
                        match (armed, blocked) {
                            (Some(method), _) => label_row(
                                format!("Auto-merge on · {method} when checks pass").into(),
                                false,
                            ),
                            (None, Some(reason)) => label_row(reason.into(), waiting),
                            (None, None) => label_row("Select method".into(), false),
                        }
                        .id("pr-merge-heading")
                        .debug_selector(|| "pr-merge-heading".into())
                        .into_any_element(),
                    );
                    body.extend(methods);
                    if armed.is_some() {
                        footer.push(
                            choice(
                                "pr-merge-auto-off",
                                "Turn off auto-merge",
                                "Leave it open until you merge".into(),
                                true,
                                false,
                            )
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.update_pr(Update::DisableAutoMerge, cx)
                            }))
                            .into_any_element(),
                        );
                    }
                    if can_defer {
                        let drills = [
                            armed.is_none().then_some((
                                "pr-merge-auto",
                                "Enable auto-merge",
                                "Merge when checks pass",
                                MergeMenu::WhenReady,
                            )),
                            Some((
                                "pr-merge-force",
                                "Force merge",
                                "Attempt before checks pass",
                                MergeMenu::Anyway,
                            )),
                        ];
                        for (id, title, about, target) in drills.into_iter().flatten() {
                            footer.push(
                                choice(id, title, about.into(), true, true)
                                    .on_click(cx.listener(move |page, _, _, cx| {
                                        page.merge_menu = target;
                                        cx.notify();
                                    }))
                                    .into_any_element(),
                            );
                        }
                    }
                }
            }
            let comment = div()
                .id("pr-merge-comment")
                .debug_selector(|| "pr-merge-comment".into())
                .mb(px(4.0))
                .px(px(10.0))
                .py(px(8.0))
                .min_h(px(72.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(theme.border_strong)
                .bg(theme.composer_surface_bg())
                .cursor_text()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|page, _, window, cx| {
                        window.focus(&page.merge_comment.read(cx).focus_handle(cx), cx)
                    }),
                )
                .child(self.merge_comment.clone());
            gpui::deferred(
                crate::popover::popover_card(theme)
                    .id("pr-merge-methods")
                    .debug_selector(|| "pr-merge-methods".into())
                    .absolute()
                    .top_full()
                    .right_0()
                    .mt(px(4.0))
                    .w(px(296.0))
                    .flex()
                    .flex_col()
                    .bg(crate::popover::surface_bg(theme))
                    .occlude()
                    .on_mouse_down_out(cx.listener(|page, _, _, cx| {
                        page.merge_menu = MergeMenu::Closed;
                        cx.notify();
                    }))
                    .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, _, cx| {
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            page.merge_menu = MergeMenu::Closed;
                            cx.notify();
                        }
                    }))
                    .child(comment)
                    .children(body)
                    .when(!footer.is_empty(), |el| {
                        el.child(crate::popover::menu_separator()).children(footer)
                    }),
            )
        });
        Some(
            div()
                .relative()
                .flex_none()
                .child(button)
                .children(menu)
                .into_any_element(),
        )
    }

    /// Merge or arm auto-merge, then post the menu's comment once GitHub
    /// accepts. A refused or uncertain merge keeps the comment for later.
    pub(super) fn submit_merge(
        &mut self,
        update: zuse_protocol::ChangeRequestUpdate,
        cx: &mut Context<Self>,
    ) {
        let comment = self.merge_comment.read(cx).text().trim().to_owned();
        if !comment.is_empty() {
            // Kept before the merge goes out: it survives the page closing.
            self.cache
                .borrow_mut()
                .merge_comments
                .insert((self.target.clone(), self.url.clone()), comment.clone());
        }
        self.merge_comment_outbox = (!comment.is_empty()).then_some(comment);
        self.update_pr(update, cx);
    }

    /// A merge comment that never posted, once the merge menu is gone
    /// because the pull request merged or closed: offered to the comment
    /// box, or dropped.
    pub(super) fn merge_comment_recovery(
        &self,
        detail: &ChangeRequestDetail,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.updating_pr || detail.state.eq_ignore_ascii_case("open") {
            return None;
        }
        let key = (self.target.clone(), self.url.clone());
        self.cache.borrow().merge_comments.get(&key)?;
        Some(
            div()
                .id("pr-merge-comment-recovery")
                .debug_selector(|| "pr-merge-comment-recovery".into())
                .mt(px(12.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(crate::typography::text_xs())
                .text_color(theme.text_muted)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child("Your merge comment wasn't posted."),
                )
                .child(
                    action("pr-merge-comment-move", "Move to comment box", theme).on_click(
                        cx.listener(|page, _, window, cx| page.move_merge_comment(window, cx)),
                    ),
                )
                .child(
                    action("pr-merge-comment-discard", "Discard", theme).on_click(cx.listener(
                        |page, _, _, cx| {
                            let key = (page.target.clone(), page.url.clone());
                            page.cache.borrow_mut().merge_comments.remove(&key);
                            page.merge_comment
                                .update(cx, |input, cx| input.set_text("", cx));
                            cx.notify();
                        },
                    )),
                )
                .into_any_element(),
        )
    }

    /// Hand the kept merge comment to the comment box, after any draft
    /// already there, to post like any other comment.
    pub(super) fn move_merge_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = (self.target.clone(), self.url.clone());
        let Some(body) = self.cache.borrow_mut().merge_comments.remove(&key) else {
            return;
        };
        let draft = self.comment_input.read(cx).text().trim_end().to_owned();
        let text = if draft.trim().is_empty() {
            body
        } else {
            format!("{draft}\n\n{body}")
        };
        self.comment_input
            .update(cx, |input, cx| input.set_text(&text, cx));
        self.merge_comment
            .update(cx, |input, cx| input.set_text("", cx));
        self.update_notice = None;
        window.focus(&self.comment_input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    pub(super) fn update_pr(
        &mut self,
        update: zuse_protocol::ChangeRequestUpdate,
        cx: &mut Context<Self>,
    ) {
        if self.updating_pr {
            return;
        }
        let Some(route) = self.route(cx) else {
            self.update_notice =
                Some("Connect to the engine before updating this pull request.".into());
            cx.notify();
            return;
        };
        let is_edit = matches!(
            &update,
            zuse_protocol::ChangeRequestUpdate::Edit { .. }
                | zuse_protocol::ChangeRequestUpdate::AddReviewers { .. }
        );
        let mut params = serde_json::json!({"url": self.url, "update": update,
            "headRefOid": self.detail.as_ref().map(|detail| &detail.head_ref_oid).filter(|head| zuse_protocol::change_request_assessment::valid_head_oid(head))});
        route.apply(&mut params);
        let mut comment_params = self.params(false);
        route.apply(&mut comment_params);
        let engine = route.engine;
        self.merge_menu = MergeMenu::Closed;
        self.more_open = false;
        self.update_notice = None;
        self.task = None;
        self.loading = false;
        self.error = None;
        // Both land on whatever the head becomes, so pin the one on screen.
        let method = if matches!(
            &update,
            zuse_protocol::ChangeRequestUpdate::Merge { .. }
                | zuse_protocol::ChangeRequestUpdate::EnableAutoMerge { .. }
        ) {
            methods::UPDATE_CHANGE_REQUEST_AT_HEAD
        } else {
            methods::UPDATE_CHANGE_REQUEST
        };
        let comment = self
            .merge_comment_outbox
            .take()
            .filter(|_| method == methods::UPDATE_CHANGE_REQUEST_AT_HEAD);
        let (cache, target, url) = (self.cache.clone(), self.target.clone(), self.url.clone());
        cache.borrow_mut().evict(&target, &url);
        self.updating_pr = true;
        // An admitted write, its comment and its cache retirement outlive
        // the open page.
        cx.spawn(async move |this, cx| {
            let call = engine.client().call(method, params);
            let deadline = cx.background_executor().timer(Duration::from_secs(60));
            futures::pin_mut!(call, deadline);
            let result = match futures::future::select(call, deadline).await {
                futures::future::Either::Left((result, _)) => result.map_err(|error| {
                    format!(
                        "Couldn't confirm the update. {} Check GitHub before trying again.",
                        failure_reason(&error)
                    )
                }),
                futures::future::Either::Right(_) => {
                    Err("The update timed out. Check GitHub before trying again.".into())
                }
            };
            let accepted = result
                .as_ref()
                .is_ok_and(|value| value["refusal"].is_null());
            // The comment goes out only once GitHub took the merge, before
            // the page reloads, whether or not the page is still open.
            let mut posted: Option<(String, Result<(), String>)> = None;
            if let (true, Some(body)) = (accepted, comment) {
                comment_params["body"] = body.clone().into();
                // Bounded like the update, so a silent engine can't leave
                // the page busy; a timed-out comment stays kept, unretried.
                let call = engine
                    .client()
                    .call(methods::POST_CHANGE_REQUEST_COMMENT, comment_params);
                let deadline = cx.background_executor().timer(Duration::from_secs(60));
                futures::pin_mut!(call, deadline);
                let outcome = match futures::future::select(call, deadline).await {
                    futures::future::Either::Left((result, _)) => result
                        .map(|_| ())
                        .map_err(|error| failure_reason(&error).to_owned()),
                    futures::future::Either::Right(_) => Err(
                        "The comment request timed out; check GitHub before posting it again."
                            .into(),
                    ),
                };
                let key = (target.clone(), url.clone());
                let mut kept = cache.borrow_mut();
                if outcome.is_ok() && kept.merge_comments.get(&key) == Some(&body) {
                    kept.merge_comments.remove(&key);
                }
                drop(kept);
                posted = Some((body, outcome));
            }
            cache.borrow_mut().evict(&target, &url);
            let _ = this.update(cx, |page, cx| {
                page.updating_pr = false;
                if is_edit && accepted {
                    page.edit_mode = None;
                }
                let mut notice = match result {
                    Ok(value) => value["refusal"].as_str().map(str::to_owned),
                    Err(error) => Some(error),
                };
                match posted {
                    Some((body, Ok(()))) => {
                        if page.merge_comment.read(cx).text().trim() == body {
                            page.merge_comment
                                .update(cx, |input, cx| input.set_text("", cx));
                        }
                    }
                    Some((body, Err(reason))) => {
                        // Kept: in the merge menu while the pull request is
                        // open, offered to the comment box once it merges.
                        if page.merge_comment.read(cx).text().trim().is_empty() {
                            page.merge_comment
                                .update(cx, |input, cx| input.set_text(&body, cx));
                        }
                        notice = Some(format!(
                            "GitHub took the merge, but the comment wasn't posted. {reason}"
                        ));
                    }
                    None => {}
                }
                page.refresh(cx);
                page.update_notice = notice;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The board knows when the pull request last changed; a chat-opened
    /// one falls back to its newest activity.
    fn age(&self, detail: &ChangeRequestDetail) -> Option<String> {
        self.preview
            .as_ref()
            .filter(|preview| preview.url == self.url)
            .map(|preview| {
                format!(
                    "updated {}",
                    crate::pull_requests::relative_time(preview.updated_at, chrono::Utc::now())
                )
            })
            .or_else(|| {
                detail
                    .activity_comments()
                    .map(|comment| {
                        if comment.created_at.is_empty() {
                            &comment.submitted_at
                        } else {
                            &comment.created_at
                        }
                    })
                    .filter(|time| !time.is_empty())
                    .max()
                    .map(|time| format!("active {}", activity_time(time)))
            })
    }

    /// The header's facts for loaded details.
    pub(super) fn header_facts(&self, detail: &ChangeRequestDetail) -> HeaderFacts {
        HeaderFacts {
            title: detail.title.clone(),
            reference: Some(short_reference(&self.url, detail.number)),
            author: detail.author.login.clone(),
            author_avatar_url: detail.author.avatar_url.clone(),
            age: self.age(detail),
            checkout: Some((
                format!("gh pr checkout {}", detail.number),
                handoff::checkout_command(detail, &self.url),
            )),
            refs: (!detail.base_ref_name.is_empty() || !detail.head_ref_name.is_empty())
                .then(|| (detail.base_ref_name.clone(), detail.head_ref_name.clone())),
            changes: Some((Some(detail.files.len()), detail.additions, detail.deletions)),
        }
    }

    /// The title, the status/checks/branch/reviews facts, then quiet sections for
    /// the description, checks, feedback and agent tools.
    pub(super) fn summary_body(
        &self,
        detail: &ChangeRequestDetail,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let header = div()
            .id("pr-detail-header")
            .debug_selector(|| "pr-detail-header".into())
            .min_w_0()
            .px(px(8.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .when(self.edit_mode == Some(EditMode::Title), |el| {
                el.children(self.editor(theme, cx))
            })
            .when(self.edit_mode != Some(EditMode::Title), |el| {
                el.child(page_title(detail.title.clone(), theme))
            })
            .child(
                div()
                    .id("pr-detail-meta")
                    .debug_selector(|| "pr-detail-meta".into())
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(crate::typography::text_sm())
                    .child(super::super::pull_request_media::avatar_with_url(
                        &detail.author.login,
                        detail.author.avatar_url.as_deref(),
                        "pr-author".into(),
                        18.0,
                        theme,
                    ))
                    .child(div().min_w_0().truncate().text_color(theme.text).child(
                        if detail.author.login.is_empty() {
                            "Deleted account".to_owned()
                        } else {
                            detail.author.login.clone()
                        },
                    ))
                    .child(div().flex_none().text_color(theme.text_faint).child("·"))
                    .child(
                        div()
                            .id("pr-detail-reference")
                            .debug_selector(|| "pr-detail-reference".into())
                            .flex_none()
                            .text_color(theme.text_muted)
                            .child(short_reference(&self.url, detail.number)),
                    )
                    .when_some(self.age(detail), |el, age| {
                        el.child(div().flex_none().text_color(theme.text_faint).child("·"))
                            .child(div().flex_none().text_color(theme.text_muted).child(age))
                    }),
            );

        let copied = handoff::checkout_command(detail, &self.url);
        let shown = format!("gh pr checkout {}", detail.number);
        let branch = div()
            .id("pr-copy-checkout")
            .debug_selector(|| "pr-copy-checkout".into())
            .role(gpui::Role::Button)
            .aria_label(tr(cx, msg::native::copy_checkout))
            .tab_index(0)
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .tip(format!("Copy {shown}"))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.text)
                    .child(detail.head_ref_name.clone()),
            )
            .child(div().flex_none().text_color(theme.text_faint).child("›"))
            .child(
                div()
                    .flex_none()
                    .text_color(theme.text)
                    .child(detail.base_ref_name.clone()),
            )
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(copied.clone()));
            });

        // Reviewers in the order they first reviewed, the author excluded.
        let mut reviewers: Vec<&str> = Vec::new();
        for review in &detail.reviews {
            let login = review.author.login.as_str();
            if !login.is_empty()
                && !login.eq_ignore_ascii_case(&detail.author.login)
                && !reviewers.contains(&login)
            {
                reviewers.push(login);
            }
        }
        let (review_label, review_color) = review_decision(&detail.review_decision, theme)
            .unwrap_or_else(|| match detail.reviews.last() {
                Some(review) if !reviewers.is_empty() => {
                    (status_style(&review.state).0, theme.text_muted)
                }
                _ => ("No reviews".to_owned(), theme.text_muted),
            });
        let reviews_value = div()
            .id("pr-review-summary")
            .debug_selector(|| "pr-review-summary".into())
            .role(gpui::Role::Button)
            .tab_index(0)
            .aria_label(match unresolved_label(detail) {
                Some(unresolved) => format!("Reviews, {review_label}, {unresolved}"),
                None => format!("Reviews, {review_label}"),
            })
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .children(reviewers.iter().take(4).enumerate().map(|(index, login)| {
                div()
                    .id(SharedString::from(format!("pr-reviewer-{index}")))
                    .flex_none()
                    .tip(login.to_string())
                    .child(super::super::pull_request_media::avatar_with_url(
                        login,
                        detail
                            .reviews
                            .iter()
                            .find(|review| review.author.login == *login)
                            .and_then(|review| review.author.avatar_url.as_deref()),
                        format!("pr-reviewer-avatar-{index}").into(),
                        18.0,
                        theme,
                    ))
            }))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(review_color)
                    .child(review_label),
            )
            .when_some(unresolved_label(detail), |el, unresolved| {
                el.child(div().flex_none().text_color(theme.text_faint).child("·"))
                    .child(
                        div()
                            .id("pr-unresolved-threads")
                            .debug_selector(|| "pr-unresolved-threads".into())
                            .flex_none()
                            .text_color(theme.text_muted)
                            .child(unresolved),
                    )
            })
            .on_click(cx.listener(|page, _, _, cx| page.select_tab(Tab::Activity, cx)));

        let branch = div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(branch)
            .child(
                div()
                    .id("pr-header-changes")
                    .debug_selector(|| "pr-header-changes".into())
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .when(!detail.files.is_empty(), |el| {
                        el.child(
                            div()
                                .text_color(theme.text_muted)
                                .child(files_label(detail.files.len())),
                        )
                    })
                    .child(super::code::counts(
                        detail.additions,
                        detail.deletions,
                        12.0,
                        theme,
                    )),
            );

        let (state_glyph, state_color, state_label) =
            state_style(&detail.state, detail.is_draft, theme);
        let auto_merging =
            detail.state.eq_ignore_ascii_case("open") && detail.auto_merge_request.is_some();
        let status = div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                crate::icons::icon(state_glyph)
                    .size(px(13.0))
                    .flex_none()
                    .text_color(state_color),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.text)
                    .child(if auto_merging {
                        format!("{state_label}, auto-merge on")
                    } else {
                        state_label.to_owned()
                    }),
            )
            .when_some(mergeability(detail), |el, (text, tone)| {
                el.child(div().flex_none().text_color(theme.text_faint).child("·"))
                    .child(
                        div()
                            .id("pr-mergeability")
                            .debug_selector(|| "pr-mergeability".into())
                            .min_w_0()
                            .truncate()
                            .text_color(match tone {
                                Tone::Good => theme.success,
                                Tone::Warning => theme.text_muted,
                                Tone::Bad => theme.danger,
                                Tone::Muted => theme.text_muted,
                            })
                            .child(text),
                    )
            });

        let properties = div()
            .id("pr-properties")
            .debug_selector(|| "pr-properties".into())
            .mt(px(8.0))
            .px(px(8.0))
            .flex()
            .flex_col()
            .child(property_row(
                "status",
                crate::icons::PULL_REQUEST,
                "Status",
                status,
                theme,
            ))
            .child(property_row(
                "checks",
                crate::icons::CHECK_CIRCLE,
                "Checks",
                checks_summary(detail, theme),
                theme,
            ))
            .child(property_row(
                "branch",
                crate::icons::GIT_BRANCH,
                "Branch",
                branch,
                theme,
            ))
            .child(property_row(
                "reviews",
                crate::icons::EYE,
                "Reviews",
                reviews_value,
                theme,
            ));

        let collapsed = self.description_collapsed;
        let description_toggle = section_toggle(
            "pr-description-toggle",
            tr(cx, msg::projects::pr_pane_description),
            None,
            collapsed,
            theme,
        )
        .on_click(cx.listener(|page, _, _, cx| {
            page.description_collapsed = !page.description_collapsed;
            cx.notify();
        }));
        let long = detail.body.len() > DESCRIPTION_LONG_BYTES
            || detail.body.lines().count() > DESCRIPTION_LONG_LINES;
        let clamped = long && !self.description_expanded;
        let editing_description = self.edit_mode == Some(EditMode::Description);
        let description = (!collapsed && !editing_description).then(|| {
            div()
                .flex()
                .flex_col()
                .pt(px(8.0))
                .child(
                    div()
                        .id("pr-description")
                        .debug_selector(|| "pr-description".into())
                        .relative()
                        .px(px(8.0))
                        .when(clamped, |el| {
                            el.max_h(px(DESCRIPTION_CLAMP)).overflow_hidden()
                        })
                        .when(detail.body.is_empty(), |el| {
                            el.text_color(theme.text_muted)
                                .child(tr(cx, msg::projects::pr_pane_no_description))
                        })
                        .when_some(
                            self.body.as_ref().filter(|_| !detail.body.is_empty()),
                            |el, body| {
                                el.child(rich_text(
                                    body,
                                    format!("{}description", self.selection_prefix),
                                    &self.url,
                                    theme,
                                    window,
                                    self.diagrams.clone(),
                                    cx.weak_entity(),
                                    true,
                                ))
                            },
                        )
                        .when(clamped, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .bottom_0()
                                    .h(px(48.0))
                                    .bg(gpui::linear_gradient(
                                        180.0,
                                        gpui::linear_color_stop(theme.panel_bg().opacity(0.0), 0.0),
                                        gpui::linear_color_stop(theme.panel_bg(), 1.0),
                                    )),
                            )
                        }),
                )
                .when(long, |el| {
                    el.child(
                        div()
                            .id("pr-description-more")
                            .debug_selector(|| "pr-description-more".into())
                            .role(gpui::Role::Button)
                            .tab_index(0)
                            .mt(px(6.0))
                            .px(px(8.0))
                            .text_size(crate::typography::text_sm())
                            .text_color(theme.text_muted)
                            .cursor_pointer()
                            .hover(|style| style.text_color(theme.text))
                            .child(if clamped { "Show more" } else { "Show less" })
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.description_expanded = !page.description_expanded;
                                cx.notify();
                            })),
                    )
                })
        });

        let total = detail.status_check_rollup.len();
        let checks_toggle = section_toggle(
            "pr-checks-toggle",
            "Checks".to_owned(),
            Some(total),
            !self.checks_expanded,
            theme,
        )
        .on_click(cx.listener(|page, _, _, cx| {
            page.checks_expanded = !page.checks_expanded;
            cx.notify();
        }));
        let checks_list = self.checks_expanded.then(|| {
            let mut ordered: Vec<_> = detail.status_check_rollup.iter().collect();
            ordered.sort_by_key(|check| check_rank(&check_status(check)));
            div()
                .id("pr-checks-list")
                .debug_selector(|| "pr-checks-list".into())
                .flex()
                .flex_col()
                .when(ordered.is_empty(), |el| {
                    el.child(
                        div()
                            .px(px(8.0))
                            .py(px(4.0))
                            .text_color(theme.text_muted)
                            .child(assessment_ci_empty_copy(detail)),
                    )
                })
                .children(
                    ordered
                        .into_iter()
                        .enumerate()
                        .map(|(index, check)| self.check_row(index, check, theme)),
                )
        });

        let feedback = feedback_items(detail);
        let feedback_count = feedback.len();
        let feedback_section =
            (feedback_count > 0 || detail.review_threads.is_none()).then(|| {
                let toggle = section_toggle(
                    "pr-feedback-toggle",
                    "Feedback".to_owned(),
                    Some(feedback_count),
                    self.feedback_collapsed,
                    theme,
                )
                .on_click(cx.listener(|page, _, _, cx| {
                    page.feedback_collapsed = !page.feedback_collapsed;
                    cx.notify();
                }));
                let rows =
                    (!self.feedback_collapsed).then(|| {
                        div()
                            .id("pr-review-preview")
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .children(feedback.iter().take(FEEDBACK_PREVIEW).map(
                                |(index, comment)| {
                                    self.feedback_row(*index, comment, theme, window, cx)
                                },
                            ))
                            .when(feedback_count > FEEDBACK_PREVIEW, |el| {
                                el.child(
                                    div()
                                        .id("pr-view-reviews")
                                        .debug_selector(|| "pr-view-reviews".into())
                                        .role(gpui::Role::Button)
                                        .tab_index(0)
                                        .mt(px(4.0))
                                        .px(px(8.0))
                                        .text_size(crate::typography::text_sm())
                                        .text_color(theme.text_muted)
                                        .cursor_pointer()
                                        .hover(|style| style.text_color(theme.text))
                                        .child(format!("View all {feedback_count}"))
                                        .on_click(cx.listener(|page, _, _, cx| {
                                            page.select_tab(Tab::Activity, cx)
                                        })),
                                )
                            })
                    });
                div()
                    .flex()
                    .flex_col()
                    .child(section_gap())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(toggle)
                            .child(
                                div()
                                    .id("pr-add-all-feedback")
                                    .debug_selector(|| "pr-add-all-feedback".into())
                                    .role(gpui::Role::Button)
                                    .tab_index(0)
                                    .mr(px(8.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .text_size(crate::typography::text_sm())
                                    .text_color(theme.text_muted)
                                    .cursor_pointer()
                                    .hover(|style| style.text_color(theme.text))
                                    .child(
                                        crate::icons::icon(crate::icons::PR_ADD_TO_CHAT)
                                            .size(px(14.0))
                                            .flex_none()
                                            .text_color(theme.text_muted),
                                    )
                                    .child("Add all")
                                    .on_click(cx.listener(|page, _, window, cx| {
                                        if let Some(detail) = &page.detail {
                                            let context = all_feedback_context(detail, &page.url);
                                            window.dispatch_action(
                                                Box::new(AddPullRequestContext(context)),
                                                cx,
                                            );
                                        }
                                    })),
                            ),
                    )
                    .when_some(feedback_resolution_summary(detail), |el, (label, tone)| {
                        el.child(
                            div()
                                .id("pr-feedback-resolution-summary")
                                .debug_selector(|| "pr-feedback-resolution-summary".into())
                                .px(px(8.0))
                                .pb(px(6.0))
                                .text_size(crate::typography::text_xs())
                                .text_color(match tone {
                                    Tone::Good => theme.success,
                                    Tone::Warning => theme.text_muted,
                                    _ => theme.text_muted,
                                })
                                .child(label),
                        )
                    })
                    .children(rows)
            });

        let agent_toggle = section_toggle(
            "pr-agent-toggle",
            "Agent".to_owned(),
            None,
            !self.agent_expanded,
            theme,
        )
        .on_click(cx.listener(|page, _, _, cx| {
            page.agent_expanded = !page.agent_expanded;
            cx.notify();
        }));
        let agent = self.agent_expanded.then(|| {
            div()
                .id("pr-agent")
                .px(px(8.0))
                .flex()
                .flex_col()
                .children(self.handoff_rows(detail, theme, cx))
                .when_some(self.watch_control.clone(), |el, control| {
                    el.child(property_row(
                        "auto-fix",
                        crate::icons::PR_REPAIR,
                        "Auto-fix CI",
                        control,
                        theme,
                    ))
                })
        });

        div()
            .id("pr-overview")
            .debug_selector(|| "pr-overview".into())
            .min_w_0()
            .flex()
            .flex_col()
            .child(header)
            .child(properties)
            .child(section_gap())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(description_toggle)
                    .when(self.edit_mode.is_none() && !self.updating_pr, |el| {
                        el.child(
                            action("pr-edit-details", "Edit description", theme)
                                .min_h(px(24.0))
                                .mr(px(8.0))
                                .on_click(cx.listener(|page, _, window, cx| {
                                    if let Some(detail) = &page.detail {
                                        let body = detail.body.clone();
                                        page.edit_body.update(cx, |input, cx| {
                                            input.set_text(&body, cx);
                                            input.move_cursor_to_start(cx);
                                        });
                                        page.edit_mode = Some(EditMode::Description);
                                        page.description_collapsed = false;
                                        page.update_notice = None;
                                        window.focus(&page.edit_body.read(cx).focus_handle(cx), cx);
                                        cx.notify();
                                    }
                                })),
                        )
                    }),
            )
            .when(editing_description && !collapsed, |el| {
                el.child(
                    div()
                        .px(px(8.0))
                        .pt(px(8.0))
                        .children(self.editor(theme, cx)),
                )
            })
            .children(description)
            .children(self.stack_section(detail, theme, cx))
            .child(div().h(px(16.0)).flex_none())
            .child(checks_toggle)
            .children(checks_list)
            .children(feedback_section)
            .child(section_gap())
            .child(agent_toggle)
            .children(agent)
    }

    /// The stack this pull request is part of, top first, down to its
    /// trunk: one line each, joined by a rail; this one is highlighted and
    /// the others open on click.
    fn stack_section(
        &self,
        detail: &ChangeRequestDetail,
        theme: &Theme,
        cx: &gpui::App,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let stack = &detail.stack;
        let position = stack
            .iter()
            .position(|entry| entry.number == detail.number)?;
        let count = stack.len();
        let trunk = stack.last()?.base_ref_name.clone();
        // A sibling opens on this page's device: its remote target, or this
        // computer named outright so nothing else picks one.
        let device = self
            .target
            .clone()
            .or_else(|| self.state.read(cx).local_device_id.clone());
        // The rail from each state mark down to the next, ending at the
        // trunk's dot.
        let rail = || {
            div()
                .absolute()
                .left(px(14.0))
                .top(px(26.0))
                .bottom(px(-8.0))
                .w(px(1.0))
                .bg(theme.border)
        };
        let rows = stack.iter().enumerate().map(|(ix, entry)| {
            let current = ix == position;
            let url = entry.url.clone();
            let device = device.clone();
            let (glyph, color, _) = state_style("OPEN", entry.is_draft, theme);
            div()
                .id(SharedString::from(format!("pr-stack-{}", entry.number)))
                .debug_selector({
                    let number = entry.number;
                    move || format!("pr-stack-{number}")
                })
                .relative()
                .min_w_0()
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .flex()
                .items_start()
                .gap(px(10.0))
                .when(current, |el| el.bg(theme.glass_hover()))
                .when(!current, |el| {
                    el.cursor_pointer()
                        .role(gpui::Role::Link)
                        .tab_index(0)
                        .hover(|style| style.bg(theme.glass_hover().opacity(0.6)))
                        .on_click(move |_, window, cx| {
                            window.dispatch_action(
                                Box::new(OpenPullRequest(url.clone(), device.clone())),
                                cx,
                            )
                        })
                })
                .child(rail())
                .child(
                    div()
                        .pt(px(2.0))
                        .child(crate::icons::icon(glyph).size(px(13.0)).text_color(color)),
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
                                .text_size(crate::typography::text_sm())
                                .text_color(if current {
                                    theme.text_strong
                                } else {
                                    theme.text
                                })
                                .child(entry.title.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(crate::typography::text_xs())
                                .text_color(theme.text_muted)
                                .child(format!("#{} · {}", entry.number, entry.head_ref_name)),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .pt(px(2.0))
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .child(format!("{}/{count}", count - ix)),
                )
        });
        Some(
            div()
                .id("pr-stack")
                .debug_selector(|| "pr-stack".into())
                .mt(px(16.0))
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(26.0))
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(crate::typography::text_sm())
                        .text_color(theme.text_muted)
                        .child("Stack")
                        .child(
                            div()
                                .text_size(crate::typography::text_xs())
                                .child(format!("{} of {count}", count - position)),
                        ),
                )
                .children(rows)
                .child(
                    div()
                        .relative()
                        .px(px(8.0))
                        .py(px(4.0))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .text_size(crate::typography::text_sm())
                        .text_color(theme.text_muted)
                        .child(
                            div().w(px(13.0)).flex().justify_center().child(
                                div()
                                    .size(px(9.0))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(theme.text_muted),
                            ),
                        )
                        // Read from a partial list, the last base may not
                        // be the trunk: say so rather than name it as one.
                        .child(if detail.stack_partial {
                            format!("{trunk} · more of the stack may continue")
                        } else {
                            trunk
                        }),
                ),
        )
    }

    fn check_row(
        &self,
        index: usize,
        check: &zuse_protocol::ChangeRequestCheck,
        theme: &Theme,
    ) -> gpui::Stateful<gpui::Div> {
        let name = if check.name.is_empty() {
            &check.context
        } else {
            &check.name
        };
        let status = check_status(check);
        let (label, glyph, tone) = status_style(if status.is_empty() {
            "PENDING"
        } else {
            &status
        });
        let (glyph, color, label_color) = match tone {
            StatusTone::Positive => (crate::icons::CHECK, theme.success, theme.text_muted),
            StatusTone::Warning => (glyph, theme.warning, theme.text_muted),
            StatusTone::Negative => (crate::icons::CLOSE_CIRCLE, theme.danger, theme.danger),
            StatusTone::Neutral | StatusTone::Merged => (
                crate::icons::INFO_CIRCLE,
                theme.text_faint,
                theme.text_muted,
            ),
        };
        // Status integrations set these links, so only web pages open: never
        // file:, smb: or app schemes.
        let link = if check.details_url.is_empty() {
            &check.target_url
        } else {
            &check.details_url
        };
        let link = url::Url::parse(link)
            .ok()
            .filter(|url| {
                url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
            })
            .map(String::from)
            .unwrap_or_default();
        let group = SharedString::from(format!("pr-check-row-{index}"));
        div()
            .id(SharedString::from(format!("pr-check-{index}")))
            .debug_selector(move || format!("pr-check-{index}"))
            .group(group.clone())
            .min_h(px(24.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(if tone == StatusTone::Warning {
                crate::loaders::retro_loader(
                    format!("pr-check-running-{index}"),
                    12.0,
                    theme.loader_glyph(),
                )
            } else {
                crate::icons::icon(glyph)
                    .size(px(12.0))
                    .flex_none()
                    .text_color(color)
                    .into_any_element()
            })
            .child(
                div()
                    .id(SharedString::from(format!("pr-check-name-{index}")))
                    .debug_selector(move || format!("pr-check-name-{index}"))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::typography::text_xs())
                    .child(name.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(crate::typography::text_xs())
                    .text_color(label_color)
                    .child(label),
            )
            // Always reserved, so the status column stays aligned.
            .child(
                div()
                    .size(px(14.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    // Shown on hover: a column of arrows reads as noise.
                    .when(!link.is_empty(), |el| {
                        el.opacity(0.0)
                            .group_hover(group, |style| style.opacity(1.0))
                            .child(
                                crate::icons::icon(crate::icons::ARROW_UP_RIGHT)
                                    .size(px(12.0))
                                    .text_color(theme.text_muted),
                            )
                    }),
            )
            .when(!link.is_empty(), |el| {
                el.cursor_pointer()
                    .role(gpui::Role::Link)
                    .tab_index(0)
                    .aria_label(format!("Open {name}"))
                    .hover(|style| style.bg(theme.glass_hover()))
                    .on_click(move |_, _, cx| cx.open_url(&link))
            })
    }

    fn feedback_row(
        &self,
        index: usize,
        comment: &zuse_protocol::ChangeRequestComment,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let id = comment.id.clone();
        let link = comment.url.clone();
        let state = (!comment.state.is_empty()).then(|| status_style(&comment.state).0);
        let time = if comment.created_at.is_empty() {
            &comment.submitted_at
        } else {
            &comment.created_at
        };
        let thread = self
            .detail
            .as_ref()
            .and_then(|detail| inline_thread(detail, index));
        let location = thread.map(thread_location);
        let resolved = thread.is_some_and(|thread| thread.is_resolved);
        let key = (
            if !comment.id.is_empty() {
                comment.id.clone()
            } else if !comment.url.is_empty() {
                comment.url.clone()
            } else {
                format!("feedback-{index}")
            },
            resolved,
        );
        let expanded = self
            .feedback_expanded
            .get(&key)
            .copied()
            .unwrap_or(!resolved);
        let hunk = expanded
            .then(|| {
                thread.and_then(|thread| {
                    let commented = match (
                        thread.start_line.or(thread.original_start_line),
                        thread.line.or(thread.original_line),
                    ) {
                        (Some(start), Some(end)) => end.saturating_sub(start) as usize + 1,
                        _ => 1,
                    };
                    let hunk = if comment.diff_hunk.is_empty() {
                        thread
                            .comments
                            .first()
                            .map(|comment| comment.diff_hunk.as_str())
                            .unwrap_or_default()
                    } else {
                        &comment.diff_hunk
                    };
                    crate::pull_request_review_hunk::review_hunk(hunk, commented, theme)
                })
            })
            .flatten();
        let hunk_unavailable = hunk.is_none();
        div()
            .id(SharedString::from(format!("pr-review-preview-{index}")))
            .min_w_0()
            .py(px(6.0))
            .pb(px(10.0))
            .rounded(px(8.0))
            .bg(super::code::card_fill(theme))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .min_w_0()
                    .px(px(8.0))
                    .py(px(4.0))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(crate::typography::text_sm())
                    .child(super::super::pull_request_media::avatar_with_url(
                        &comment.author.login,
                        comment.author.avatar_url.as_deref(),
                        format!("pr-review-avatar-{index}").into(),
                        18.0,
                        theme,
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(if comment.author.login.is_empty() {
                                "Deleted account".to_owned()
                            } else {
                                comment.author.login.clone()
                            }),
                    )
                    .children(state.map(|state| {
                        div()
                            .flex_none()
                            .text_size(crate::typography::text_xs())
                            .text_color(theme.text_muted)
                            .child(state)
                    }))
                    .child(
                        div()
                            .flex_none()
                            .text_size(crate::typography::text_xs())
                            .text_color(theme.text_muted)
                            .child(activity_time(time)),
                    )
                    .when_some(thread, |el, thread| {
                        el.when(thread.is_outdated, |el| {
                            el.child(super::status_pill(
                                "Outdated",
                                crate::icons::DANGER_TRIANGLE,
                                theme.warning,
                            ))
                        })
                        .child(
                            div()
                                .id(SharedString::from(format!(
                                    "pr-feedback-resolution-{index}"
                                )))
                                .debug_selector(move || format!("pr-feedback-resolution-{index}"))
                                .child(if thread.is_resolved {
                                    super::status_pill(
                                        "Resolved",
                                        crate::icons::CHECK_CIRCLE,
                                        theme.success,
                                    )
                                } else {
                                    super::status_pill(
                                        "Unresolved",
                                        crate::icons::INFO_CIRCLE,
                                        theme.text_muted,
                                    )
                                }),
                        )
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("pr-feedback-location-{index}")))
                            .flex_1()
                            .min_w_0()
                            .when(!expanded, |el| {
                                el.when_some(location.as_ref(), |el, location| {
                                    el.font_family(theme.font_mono.clone())
                                        .text_size(crate::typography::text_xs())
                                        .text_color(theme.text_muted)
                                        .truncate()
                                        .tip(location.clone())
                                        .child(short_location(location))
                                })
                            }),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("pr-feedback-toggle-{index}")))
                            .debug_selector(move || format!("pr-feedback-toggle-{index}"))
                            .role(gpui::Role::Button)
                            .tab_index(0)
                            .aria_label(if expanded {
                                "Collapse feedback"
                            } else {
                                "Expand feedback"
                            })
                            .aria_expanded(expanded)
                            .cursor_pointer()
                            .p(px(4.0))
                            .rounded(px(4.0))
                            .hover(|style| style.bg(theme.glass_hover()))
                            .child(
                                crate::icons::icon(if expanded {
                                    crate::icons::ALT_ARROW_DOWN
                                } else {
                                    crate::icons::ALT_ARROW_RIGHT
                                })
                                .size(px(14.0))
                                .text_color(theme.text_muted),
                            )
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.feedback_expanded.insert(key.clone(), !expanded);
                                cx.notify();
                            })),
                    )
                    .child(
                        action("pr-review-add", "Add to chat", theme).on_click(cx.listener(
                            move |page, _, window, cx| {
                                if let Some(context) = page.feedback_context(index, &id) {
                                    window.dispatch_action(
                                        Box::new(AddPullRequestContext(context)),
                                        cx,
                                    );
                                }
                            },
                        )),
                    )
                    .when(!link.is_empty(), |el| {
                        el.child(
                            action("pr-review-open", "Open on GitHub", theme)
                                .on_click(move |_, _, cx| cx.open_url(&link)),
                        )
                    }),
            )
            .when(expanded, |el| {
                el.children(
                    location
                        .filter(|location| !location.is_empty())
                        .map(|location| {
                            div()
                                .pl(px(34.0))
                                .font_family(theme.font_mono.clone())
                                .text_size(crate::typography::text_xs())
                                .text_color(theme.text_muted)
                                .child(location)
                        }),
                )
                .children(
                    self.activity_bodies
                        .get(index)
                        .filter(|_| !comment.body.is_empty())
                        .map(|body| {
                            div()
                                .debug_selector(move || format!("pr-feedback-body-{index}"))
                                .pl(px(34.0))
                                .pr(px(8.0))
                                .py(px(2.0))
                                .min_w_0()
                                .child(rich_text(
                                    &if thread.is_some() {
                                        body.clone()
                                    } else {
                                        super::super::pull_request_media::feedback_preview(body)
                                    },
                                    format!("{}feedback-{index}", self.selection_prefix),
                                    &self.url,
                                    theme,
                                    window,
                                    self.diagrams.clone(),
                                    cx.weak_entity(),
                                    false,
                                ))
                        }),
                )
                .when(thread.is_some(), |el| {
                    el.child(
                        div()
                            .debug_selector(move || format!("pr-feedback-diff-{index}"))
                            .ml(px(34.0))
                            .mr(px(8.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(theme.border)
                            .overflow_hidden()
                            .min_w_0()
                            .children(hunk)
                            .when(hunk_unavailable, |el| {
                                el.child(
                                    div()
                                        .px(px(12.0))
                                        .py(px(8.0))
                                        .text_size(crate::typography::text_xs())
                                        .text_color(theme.text_muted)
                                        .child("Code context unavailable for this thread."),
                                )
                            }),
                    )
                })
                .when(!comment.body.is_empty(), |el| {
                    el.child(
                        div()
                            .id(SharedString::from(format!("pr-feedback-activity-{index}")))
                            .pl(px(34.0))
                            .text_size(crate::typography::text_xs())
                            .text_color(theme.text_muted)
                            .cursor_pointer()
                            .hover(|style| style.text_color(theme.text))
                            .child("View in activity")
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.select_tab(super::Tab::Activity, cx)
                            })),
                    )
                })
            })
    }
}

/// Failures first, then what is still running, then the settled rest.
fn check_rank(status: &str) -> u8 {
    if check_failed(status) {
        0
    } else if matches!(status, "SUCCESS") {
        2
    } else if matches!(status, "NEUTRAL" | "SKIPPED") {
        3
    } else {
        1
    }
}

fn section_gap() -> gpui::Div {
    div().h(px(12.0)).flex_none()
}

/// A quiet section heading that folds what follows it.
fn section_toggle(
    id: &'static str,
    label: String,
    count: Option<usize>,
    collapsed: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .role(gpui::Role::Button)
        .tab_index(0)
        .aria_label(label.clone())
        .aria_expanded(!collapsed)
        .h(px(26.0))
        .px(px(8.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(crate::typography::text_sm())
        .text_color(theme.text_muted)
        .cursor_pointer()
        .hover(|style| style.text_color(theme.text))
        .child(label)
        .children(count.map(|count| div().child(count.to_string())))
        .child(
            crate::icons::icon(if collapsed {
                crate::icons::ALT_ARROW_RIGHT
            } else {
                crate::icons::ALT_ARROW_DOWN
            })
            .size(px(12.0))
            .flex_none()
            .text_color(theme.text_muted),
        )
}

/// How the mergeability fact reads: a tone for its tint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tone {
    Good,
    Warning,
    Bad,
    Muted,
}

/// Whether an open pull request can merge, in a few words, for the Status
/// row. None once it is merged or closed.
pub(super) fn mergeability(detail: &ChangeRequestDetail) -> Option<(&'static str, Tone)> {
    if !detail.state.eq_ignore_ascii_case("open") {
        return None;
    }
    Some(if detail.is_draft {
        ("Not ready for review", Tone::Muted)
    } else if detail.mergeable == "CONFLICTING" {
        ("Merge conflicts", Tone::Bad)
    } else if can_merge(detail) {
        ("Ready to merge", Tone::Good)
    } else {
        let blocker = merge_blocker(detail);
        let assessment = Facts::from_detail(detail).assess();
        let tone = if assessment.ci.state == CiState::Failed {
            Tone::Bad
        } else {
            Tone::Warning
        };
        (blocker, tone)
    })
}

/// What the header's primary button offers for this pull request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PrimaryAction {
    /// Merged or closed: no button.
    Hidden,
    /// An update is in flight.
    Busy,
    /// A draft: Ready for review.
    MarkReady,
    /// Merge goes straight through (squash first in its menu).
    Merge,
    /// Merge can't go straight through; the reason is its tooltip and the
    /// menu's heading. The menu still offers the existing overrides
    /// (auto-merge, force merge) when GitHub could accept them.
    MergeBlocked(&'static str),
}

pub(super) fn primary_action(detail: &ChangeRequestDetail, busy: bool) -> PrimaryAction {
    if !detail.state.eq_ignore_ascii_case("open") {
        PrimaryAction::Hidden
    } else if busy {
        PrimaryAction::Busy
    } else if detail.is_draft {
        PrimaryAction::MarkReady
    } else if can_merge(detail) {
        PrimaryAction::Merge
    } else {
        PrimaryAction::MergeBlocked(merge_blocker(detail))
    }
}

/// Unresolved review threads, when GitHub returned threads at all.
pub(super) fn unresolved_threads(detail: &ChangeRequestDetail) -> Option<usize> {
    detail
        .review_threads
        .as_ref()
        .map(|threads| threads.iter().filter(|thread| !thread.is_resolved).count())
}

/// Resolution is a property of inline threads, not general comments or reviews.
fn feedback_resolution_summary(detail: &ChangeRequestDetail) -> Option<(String, Tone)> {
    let Some(threads) = &detail.review_threads else {
        return Some((
            "Review thread status unavailable. Refresh or open on GitHub to verify.".into(),
            Tone::Warning,
        ));
    };
    if threads.is_empty() {
        return None;
    }
    let unresolved = threads.iter().filter(|thread| !thread.is_resolved).count();
    let resolved = threads.len() - unresolved;
    Some((
        format!("Review threads: {unresolved} unresolved · {resolved} resolved"),
        if unresolved == 0 {
            Tone::Good
        } else {
            Tone::Warning
        },
    ))
}

/// "1 unresolved thread", "3 unresolved threads"; nothing when all resolved.
pub(super) fn unresolved_label(detail: &ChangeRequestDetail) -> Option<String> {
    match unresolved_threads(detail)? {
        0 => None,
        1 => Some("1 unresolved thread".into()),
        n => Some(format!("{n} unresolved threads")),
    }
}

/// GitHub CLI summary file lists may be capped at 100 entries.
pub(super) fn files_label(count: usize) -> String {
    if count >= 100 {
        format!("{count}+ files")
    } else {
        format!("{count} {}", if count == 1 { "file" } else { "files" })
    }
}

pub(super) fn can_merge(detail: &ChangeRequestDetail) -> bool {
    let assessment = Facts::from_detail(detail).assess();
    detail.state.eq_ignore_ascii_case("open")
        && !detail.is_draft
        && detail.mergeable == "MERGEABLE"
        && zuse_protocol::change_request_assessment::valid_head_oid(&detail.head_ref_oid)
        && assessment.blockers.is_empty()
        && !matches!(
            assessment.ci.state,
            CiState::Pending | CiState::Failed | CiState::Unknown
        )
}

/// Merge can be attempted right away: GitHub says it's ready, or hasn't
/// assessed it yet and nothing known stands in the way. GitHub still
/// decides, and the merge is pinned to the head on screen.
pub(super) fn merge_goes_through(detail: &ChangeRequestDetail) -> bool {
    if can_merge(detail) {
        return true;
    }
    let assessment = Facts::from_detail(detail).assess();
    detail.state.eq_ignore_ascii_case("open")
        && !detail.is_draft
        && !detail.mergeable.eq_ignore_ascii_case("CONFLICTING")
        && zuse_protocol::change_request_assessment::valid_head_oid(&detail.head_ref_oid)
        && assessment.blockers.is_empty()
        && !matches!(assessment.ci.state, CiState::Pending | CiState::Failed)
}

/// GitHub's merge method (`SQUASH`, `MERGE`, `REBASE`) in words.
fn merge_method_label(raw: &str) -> &'static str {
    match raw.to_ascii_uppercase().as_str() {
        "MERGE" => "Merge commit",
        "REBASE" => "Rebase",
        _ => "Squash",
    }
}

/// Auto-merge and Force merge need a head to pin and a tree GitHub could
/// merge; conflicts can't be waited out or forced through.
fn can_defer_merge(detail: &ChangeRequestDetail) -> bool {
    !can_merge(detail)
        && detail.state.eq_ignore_ascii_case("open")
        && !detail.is_draft
        && detail.mergeable != "CONFLICTING"
        && zuse_protocol::change_request_assessment::valid_head_oid(&detail.head_ref_oid)
}

/// Why Merge can't go straight through, for the top of its menu.
fn merge_blocker(detail: &ChangeRequestDetail) -> &'static str {
    let assessment = Facts::from_detail(detail).assess();
    // Conflicts first: they need work before anything else can merge it.
    if detail.mergeable.eq_ignore_ascii_case("CONFLICTING") {
        "Merge conflicts"
    } else if let Some(blocker) = assessment.blockers.first() {
        blocker.label()
    } else if assessment.ci.state == CiState::Pending {
        "Waiting on checks"
    } else {
        "Merge status unknown"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pull_request_test_support::{self as fixture, ScriptedRpc};
    use std::sync::Mutex;

    #[test]
    fn deferred_merges_need_a_pinned_head_and_no_conflicts() {
        let pending = ChangeRequestDetail {
            state: "OPEN".into(),
            mergeable: "MERGEABLE".into(),
            head_ref_oid: "a".repeat(40),
            status_check_rollup: vec![zuse_protocol::ChangeRequestCheck {
                name: "engine".into(),
                status: "IN_PROGRESS".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(!can_merge(&pending));
        assert!(can_defer_merge(&pending));
        for blocked in [
            ChangeRequestDetail {
                mergeable: "CONFLICTING".into(),
                ..pending.clone()
            },
            ChangeRequestDetail {
                head_ref_oid: String::new(),
                ..pending.clone()
            },
            ChangeRequestDetail {
                is_draft: true,
                ..pending.clone()
            },
            ChangeRequestDetail {
                state: "MERGED".into(),
                ..pending.clone()
            },
        ] {
            assert!(!can_defer_merge(&blocked));
        }
    }

    fn open_green() -> ChangeRequestDetail {
        ChangeRequestDetail {
            state: "OPEN".into(),
            mergeable: "MERGEABLE".into(),
            review_decision: "APPROVED".into(),
            head_ref_oid: "a".repeat(40),
            status_check_rollup: vec![zuse_protocol::ChangeRequestCheck {
                name: "test".into(),
                status: "COMPLETED".into(),
                conclusion: "SUCCESS".into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn with_check(status: &str, conclusion: &str) -> ChangeRequestDetail {
        ChangeRequestDetail {
            status_check_rollup: vec![zuse_protocol::ChangeRequestCheck {
                name: "test".into(),
                status: status.into(),
                conclusion: conclusion.into(),
                ..Default::default()
            }],
            ..open_green()
        }
    }

    #[test]
    fn merge_goes_through_unless_something_known_blocks_it() {
        assert!(merge_goes_through(&open_green()));
        // Not yet assessed by GitHub: try it rather than wait for a toggle.
        let unknown = ChangeRequestDetail {
            mergeable: "UNKNOWN".into(),
            ..open_green()
        };
        assert!(merge_goes_through(&unknown));
        let conflicting = ChangeRequestDetail {
            mergeable: "CONFLICTING".into(),
            ..open_green()
        };
        assert!(!merge_goes_through(&conflicting));
        assert!(!merge_goes_through(&with_check("IN_PROGRESS", "")));
        assert!(!merge_goes_through(&with_check("COMPLETED", "FAILURE")));
        let changes = ChangeRequestDetail {
            review_decision: "CHANGES_REQUESTED".into(),
            ..open_green()
        };
        assert!(!merge_goes_through(&changes));
        let draft = ChangeRequestDetail {
            is_draft: true,
            ..open_green()
        };
        assert!(!merge_goes_through(&draft));
        let unpinned = ChangeRequestDetail {
            head_ref_oid: String::new(),
            ..unknown
        };
        assert!(!merge_goes_through(&unpinned));
    }

    #[test]
    fn primary_action_enables_merge_only_when_github_would_accept_it() {
        assert_eq!(primary_action(&open_green(), false), PrimaryAction::Merge);
        assert_eq!(primary_action(&open_green(), true), PrimaryAction::Busy);
        let draft = ChangeRequestDetail {
            is_draft: true,
            ..open_green()
        };
        assert_eq!(primary_action(&draft, false), PrimaryAction::MarkReady);
        for state in ["MERGED", "CLOSED"] {
            let done = ChangeRequestDetail {
                state: state.into(),
                ..open_green()
            };
            assert_eq!(primary_action(&done, false), PrimaryAction::Hidden);
        }
        let conflicting = ChangeRequestDetail {
            mergeable: "CONFLICTING".into(),
            ..open_green()
        };
        assert_eq!(
            primary_action(&conflicting, false),
            PrimaryAction::MergeBlocked("Merge conflicts")
        );
        assert_eq!(
            primary_action(&with_check("COMPLETED", "FAILURE"), false),
            PrimaryAction::MergeBlocked("CI failing")
        );
        assert_eq!(
            primary_action(&with_check("IN_PROGRESS", ""), false),
            PrimaryAction::MergeBlocked("Waiting on checks")
        );
        let changes = ChangeRequestDetail {
            review_decision: "CHANGES_REQUESTED".into(),
            ..open_green()
        };
        assert_eq!(
            primary_action(&changes, false),
            PrimaryAction::MergeBlocked("Changes requested")
        );
    }

    #[test]
    fn mergeability_reads_the_state_and_its_blocker() {
        assert_eq!(
            mergeability(&open_green()),
            Some(("Ready to merge", Tone::Good))
        );
        let draft = ChangeRequestDetail {
            is_draft: true,
            mergeable: "CONFLICTING".into(),
            ..open_green()
        };
        assert_eq!(
            mergeability(&draft),
            Some(("Not ready for review", Tone::Muted))
        );
        let conflicting = ChangeRequestDetail {
            mergeable: "CONFLICTING".into(),
            ..with_check("COMPLETED", "FAILURE")
        };
        assert_eq!(
            mergeability(&conflicting),
            Some(("Merge conflicts", Tone::Bad))
        );
        assert_eq!(
            mergeability(&with_check("COMPLETED", "FAILURE")),
            Some(("CI failing", Tone::Bad))
        );
        assert_eq!(
            mergeability(&with_check("QUEUED", "")),
            Some(("Waiting on checks", Tone::Warning))
        );
        let merged = ChangeRequestDetail {
            state: "MERGED".into(),
            ..open_green()
        };
        assert_eq!(mergeability(&merged), None);
    }

    #[test]
    fn unresolved_threads_and_file_counts_map_to_words() {
        let thread = |resolved| zuse_protocol::ChangeRequestReviewThread {
            is_resolved: resolved,
            ..Default::default()
        };
        let mut detail = open_green();
        assert_eq!(unresolved_threads(&detail), None, "threads unavailable");
        assert_eq!(unresolved_label(&detail), None);
        detail.review_threads = Some(vec![thread(true)]);
        assert_eq!(unresolved_threads(&detail), Some(0));
        assert_eq!(unresolved_label(&detail), None);
        detail.review_threads = Some(vec![thread(false), thread(true)]);
        assert_eq!(
            unresolved_label(&detail).as_deref(),
            Some("1 unresolved thread")
        );
        detail.review_threads = Some(vec![thread(false), thread(false), thread(true)]);
        assert_eq!(
            unresolved_label(&detail).as_deref(),
            Some("2 unresolved threads")
        );
        assert_eq!(files_label(1), "1 file");
        assert_eq!(files_label(6), "6 files");
        assert_eq!(files_label(99), "99 files");
        assert_eq!(files_label(100), "100+ files");
    }

    #[test]
    fn feedback_resolution_distinguishes_unknown_and_counts_threads_not_replies() {
        let mut detail = open_green();
        let (label, tone) = feedback_resolution_summary(&detail).unwrap();
        assert!(label.contains("unavailable"));
        assert_eq!(tone, Tone::Warning);

        detail.review_threads = Some(vec![]);
        assert_eq!(feedback_resolution_summary(&detail), None);

        detail.review_threads = Some(vec![
            zuse_protocol::ChangeRequestReviewThread {
                is_resolved: false,
                is_outdated: true,
                comments: vec![Default::default(), Default::default()],
                ..Default::default()
            },
            zuse_protocol::ChangeRequestReviewThread {
                is_resolved: true,
                ..Default::default()
            },
        ]);
        assert_eq!(
            feedback_resolution_summary(&detail),
            Some((
                "Review threads: 1 unresolved · 1 resolved".into(),
                Tone::Warning
            )),
            "an outdated thread remains unresolved and replies don't inflate the count",
        );
        detail.review_threads.as_mut().unwrap()[0].is_resolved = true;
        assert_eq!(
            feedback_resolution_summary(&detail),
            Some((
                "Review threads: 0 unresolved · 2 resolved".into(),
                Tone::Good
            )),
        );
    }

    #[gpui::test]
    fn feedback_cards_show_thread_status_for_roots_and_replies(cx: &mut gpui::TestAppContext) {
        fixture::init(cx);
        let (page, cx) = cx.add_window_view(|window, cx| {
            let comment = || zuse_protocol::ChangeRequestComment {
                author: zuse_protocol::ChangeRequestActor {
                    login: "reviewer".into(),
                    ..Default::default()
                },
                body: "**Check the recovery limit.**\n\nInclude all packets.\n\nKeep the explanation visible.".into(),
                diff_hunk: "@@ -74,2 +74,2 @@\n-old_limit\n+new_limit".into(),
                ..Default::default()
            };
            let mut detail = open_green();
            detail.comments = vec![comment()];
            detail.reviews = vec![comment()];
            detail.review_threads = Some(vec![
                zuse_protocol::ChangeRequestReviewThread {
                    comments: vec![comment(), comment()],
                    is_outdated: true,
                    ..Default::default()
                },
                zuse_protocol::ChangeRequestReviewThread {
                    comments: vec![comment()],
                    is_resolved: true,
                    ..Default::default()
                },
            ]);
            let url = "https://github.com/acme/app/pull/1";
            let cache = Rc::new(RefCell::new(PullRequestCache::default()));
            cache.borrow_mut().put(
                None,
                url.into(),
                DetailSnapshot {
                    discussion_loaded: true,
                    activity: detail.activity_comments()
                        .map(|comment| crate::markdown::parse_full(&comment.body)).collect(),
                    detail,
                    body: crate::markdown::parse_full(""),
                    fetched: Instant::now(),
                    detail_fetched: Some(Instant::now()),
                    diff: None,
                    diff_refresh_owed: false,
                },
            );
            PullRequestDetailPage::new(
                fixture::state(cx, None),
                url.into(),
                None,
                cache,
                None,
                window,
                cx,
            )
        });
        cx.simulate_resize(gpui::size(px(900.0), px(2000.0)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("pr-feedback-resolution-summary").is_some());
        for (index, selector) in [
            "pr-feedback-resolution-0",
            "pr-feedback-resolution-1",
            "pr-feedback-resolution-2",
            "pr-feedback-resolution-3",
            "pr-feedback-resolution-4",
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                cx.debug_bounds(selector).is_some(),
                index >= 2,
                "only inline comments and their replies have a resolution status",
            );
        }
        assert!(cx.debug_bounds("pr-feedback-body-2").is_some());
        assert!(cx.debug_bounds("pr-feedback-diff-2").is_some());
        assert!(cx.debug_bounds("pr-review-hunk").is_some());
        assert!(
            cx.debug_bounds("pr-feedback-body-4").is_none(),
            "resolved starts collapsed"
        );
        assert!(cx.debug_bounds("pr-feedback-diff-4").is_none());
        let toggle = cx.debug_bounds("pr-feedback-toggle-4").unwrap();
        cx.simulate_click(toggle.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("pr-feedback-body-4").is_some());
        assert!(cx.debug_bounds("pr-feedback-diff-4").is_some());
        let toggle = cx.debug_bounds("pr-feedback-toggle-2").unwrap();
        cx.simulate_click(toggle.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("pr-feedback-body-2").is_none());
        assert!(cx.debug_bounds("pr-feedback-diff-2").is_none());
        // Resolution changes reset the default, independently of previous toggles.
        page.update(cx, |page, cx| {
            page.detail
                .as_mut()
                .unwrap()
                .review_threads
                .as_mut()
                .unwrap()[0]
                .is_resolved = true;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("pr-feedback-body-3").is_none());
        page.update(cx, |page, cx| {
            page.detail.as_mut().unwrap().review_threads = None;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("pr-feedback-resolution-summary").is_some());
        assert!(cx.debug_bounds("pr-feedback-resolution-2").is_none());
    }

    #[gpui::test]
    fn pull_request_merge_outcome_survives_a_later_refresh(cx: &mut gpui::TestAppContext) {
        fixture::init(cx);
        let url = "https://github.com/acme/app/pull/1";
        let window = cx.add_window(|window, cx| {
            PullRequestDetailPage::new(
                fixture::state(cx, None),
                url.into(),
                None,
                Rc::new(RefCell::new(PullRequestCache::default())),
                None,
                window,
                cx,
            )
        });
        window
            .update(cx, |page, _, cx| {
                page.update_notice = Some("Merge refused".into());
                page.error = Some("Stale read error".into());
                page.accept_snapshot(
                    Ok(DetailSnapshot {
                        discussion_loaded: true,
                        detail: ChangeRequestDetail {
                            url: url.into(),
                            ..Default::default()
                        },
                        body: crate::markdown::parse_full(""),
                        activity: vec![],
                        fetched: Instant::now(),
                        detail_fetched: Some(Instant::now()),
                        diff: None,
                        diff_refresh_owed: false,
                    }),
                    cx,
                );
                assert_eq!(page.error, None);
                assert_eq!(page.update_notice.as_deref(), Some("Merge refused"));
            })
            .unwrap();
    }

    #[gpui::test]
    fn pull_request_merge_keeps_its_receipt_and_retires_cache_after_closing(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = fixture::runtime();
        let _runtime = runtime.enter();
        fixture::init(cx);
        let release = Arc::new(tokio::sync::Notify::new());
        let calls = Arc::new(Mutex::new(Vec::new()));
        let rpc = ScriptedRpc::new({
            let release = release.clone();
            let calls = calls.clone();
            move |method, params| {
                let release = release.clone();
                let calls = calls.clone();
                async move {
                    assert_eq!(method, methods::UPDATE_CHANGE_REQUEST_AT_HEAD);
                    calls.lock().unwrap().push(params);
                    release.notified().await;
                    zuse_rpc::RpcReply::value(&serde_json::json!({"refusal": null}))
                }
            }
        });
        let url = "https://github.com/acme/app/pull/1";
        let snapshot = || DetailSnapshot {
            discussion_loaded: true,
            detail: ChangeRequestDetail {
                url: url.into(),
                head_ref_oid: "a".repeat(40),
                ..Default::default()
            },
            body: crate::markdown::parse_full(""),
            activity: vec![],
            fetched: Instant::now(),
            detail_fetched: Some(Instant::now()),
            diff: None,
            diff_refresh_owed: false,
        };
        let cache = Rc::new(RefCell::new(PullRequestCache::default()));
        cache.borrow_mut().put(None, url.into(), snapshot());
        let window = cx.add_window(|window, cx| {
            PullRequestDetailPage::new(
                fixture::state(cx, Some(rpc.client())),
                url.into(),
                None,
                cache.clone(),
                None,
                window,
                cx,
            )
        });
        window
            .update(cx, |page, _, cx| {
                let update = zuse_protocol::ChangeRequestUpdate::Merge {
                    method: zuse_protocol::ChangeRequestMergeMethod::Squash,
                };
                page.update_pr(update.clone(), cx);
                page.update_pr(update, cx);
            })
            .unwrap();
        rpc.settle(cx, &runtime, |_| calls.lock().unwrap().len() == 1);
        assert!(cache.borrow_mut().get(&None, url).is_none());
        assert_eq!(calls.lock().unwrap()[0]["headRefOid"], "a".repeat(40));
        // A read from another view during the write must also be retired.
        cache.borrow_mut().put(None, url.into(), snapshot());
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        release.notify_one();
        rpc.settle(cx, &runtime, |_| {
            cache.borrow_mut().get(&None, url).is_none()
        });
        assert_eq!(
            calls.lock().unwrap().len(),
            1,
            "closing never replays the write"
        );
    }
}
