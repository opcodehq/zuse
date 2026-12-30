//! The Summary tab: the title, status/checks/branch/reviews facts, then quiet
//! sections for the description, checks, feedback and folded agent tools.
use super::*;
use crate::localization::message as tr;
use crate::pull_request_flows::{PullRequestFlowControl, Tone as FlowTone};
use zuse_i18n::messages as msg;
use zuse_protocol::pull_request_flows::MergeService;

/// Width of the property rows' label column (icon and name).
/// A description this long starts clamped behind Show more.
const DESCRIPTION_LONG_BYTES: usize = 360;
const DESCRIPTION_LONG_LINES: usize = 8;
const DESCRIPTION_CLAMP: f32 = 132.0;
/// From this pane width the status card gets a column beside the reading
/// column, which keeps its comfortable measure.
pub(super) const WIDE_SUMMARY: f32 = 960.0;
/// Below this pane width Merge shows only its glyph, so the toolbar fits.
const COMPACT_MERGE: f32 = 400.0;
const SIDE_COLUMN: f32 = 320.0;
/// The lifecycle chip over the title, and the space between header rows.
const STATE_CHIP_HEIGHT: f32 = 22.0;
const HEADER_GAP: f32 = 10.0;
const SIDE_COLUMN_GAP: f32 = 32.0;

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
        "MERGED" => (crate::icons::GIT_MERGE, theme.merged(), "Merged"),
        "CLOSED" => (crate::icons::PULL_REQUEST_CLOSED, theme.danger, "Closed"),
        "DRAFT" => (crate::icons::PULL_REQUEST_DRAFT, theme.text_muted, "Draft"),
        _ => (crate::icons::PULL_REQUEST, theme.success, "Open"),
    }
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
            .text_size(crate::typography::ui_rems(20.0))
            .line_height(crate::typography::ui_rems(28.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text_strong)
            .child(SensitiveText::new(title)),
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

/// What the status card counts as comments: every issue-level and inline
/// comment, and the reviews that say something; a bare approval is a review,
/// not a comment.
fn status_comments(detail: &ChangeRequestDetail) -> Vec<&zuse_protocol::ChangeRequestComment> {
    detail
        .comments
        .iter()
        .chain(
            detail
                .reviews
                .iter()
                .filter(|review| !review.body.trim().is_empty()),
        )
        .chain(
            detail
                .review_threads
                .iter()
                .flatten()
                .flat_map(|thread| &thread.comments),
        )
        .collect()
}

/// The checks rollup in words, e.g. "1 failing, 4 running, 2 passed".
fn checks_text(detail: &ChangeRequestDetail, state: CiState) -> String {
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
    if total == 0 {
        match state {
            CiState::Unknown => "CI unavailable".to_owned(),
            CiState::NoChecks => "No checks reported".to_owned(),
            _ => status_style(ci_status(detail)).0,
        }
    } else if passed == total {
        // The list GitHub returned can be partial: when every listed check
        // passed, the aggregate still names the outcome.
        match state {
            CiState::Failed => "CI failing".to_owned(),
            CiState::Pending => "Checks running".to_owned(),
            CiState::Skipped => "Checks skipped".to_owned(),
            _ => format!("All {total} passed"),
        }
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
    }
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
        // It merges by itself, so there is nothing to press here.
        let queued = !draft && self.flows.read(cx).queued();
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
        let solid = !busy && (draft || live) && armed.is_none() && !queued;
        let compact = self.page_width.is_some_and(|width| width < COMPACT_MERGE);
        // A solid near-white pill when it can merge, the toolbar's soft
        // pill otherwise; the glyphs match the label.
        let tint = if solid {
            theme.on_solid
        } else if armed.is_some() {
            theme.success
        } else {
            theme.text_muted
        };
        let face = if solid { theme.solid } else { theme.pill_bg() };
        let hover_face = if solid {
            theme.solid.opacity(0.88)
        } else {
            theme.pill_hover()
        };
        let button = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .bg(face)
            .hover(move |style| style.bg(hover_face))
            .text_size(crate::typography::text_xs())
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(if solid { theme.on_solid } else { theme.text })
            .cursor_pointer()
            .id("pr-primary-merge")
            .debug_selector(|| "pr-primary-merge".into())
            .role(gpui::Role::Button)
            // A draft's button marks it ready, which no merge blocker stops.
            .aria_label(match (blocked, armed) {
                _ if draft => label.to_owned(),
                _ if queued => format!("{label}, in the merge queue"),
                (_, Some(method)) => format!("Auto-merge on, {method} when checks pass"),
                (Some(reason), None) => format!("{label}, blocked: {reason}"),
                (None, None) => label.to_owned(),
            })
            .when(!draft, |el| match (blocked, armed) {
                _ if queued => el.tip("In the merge queue"),
                (_, Some(method)) => el.tip(format!("Merges with {method} when checks pass")),
                (Some(reason), None) => el.tip(format!("Can't merge yet: {reason}")),
                (None, None) => el,
            })
            .tab_index(if busy || queued { -1 } else { 0 })
            .flex_none()
            .h(px(super::TOOLBAR_CONTROL_HEIGHT))
            .pl(px(9.0))
            .pr(px(if draft || busy { 10.0 } else { 0.0 }))
            .gap(px(6.0))
            .map(|el| {
                crate::card::squircle(
                    el,
                    crate::card::SMALL_PILL_SQUIRCLE,
                    theme.panel_bg(),
                    None,
                    theme,
                )
            })
            .child(
                crate::icons::icon(if armed.is_some() {
                    crate::icons::CLOCK_CIRCLE
                } else {
                    crate::icons::GIT_MERGE
                })
                .size(px(12.0))
                .flex_none()
                .text_color(tint),
            )
            // A narrow pane keeps Merge to its glyph; the label is its name.
            .when(!compact, |el| el.child(label))
            // A split button: the action, a hairline, then the chevron that
            // says a choice of methods follows.
            .when(!draft && !busy && !compact, |el| {
                el.child(
                    div()
                        .h_full()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().w(px(1.0)).h(px(14.0)).bg(tint.opacity(0.22)))
                        .child(
                            div().h_full().pr(px(7.0)).flex().items_center().child(
                                crate::icons::icon(crate::icons::ALT_ARROW_DOWN)
                                    .size(px(10.0))
                                    .text_color(tint),
                            ),
                        ),
                )
            })
            .when(compact, |el| el.px(px(8.0)))
            // Only when no blocked or armed tooltip already names it.
            .when(
                compact && (draft || (!queued && blocked.is_none() && armed.is_none())),
                |el| el.tip(label),
            )
            .when(busy || queued, |el| el.opacity(0.6).cursor_default())
            .when(!busy && !queued, |el| {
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
        let open = self.merge_menu != MergeMenu::Closed && !busy && !draft && !queued;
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
                    .py(px(5.0))
                    .text_size(crate::typography::text_xs())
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
                            .gap(px(1.0))
                            .child(
                                div()
                                    .truncate()
                                    .line_height(px(16.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme.text_strong)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.0))
                                    .line_height(px(14.0))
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
                // A section label, quieter than the choices under it.
                div()
                    .px(px(8.0))
                    .pt(px(6.0))
                    .pb(px(2.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(11.0))
                    .line_height(px(14.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_faint)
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
                    if self.flows.read(cx).can_queue() {
                        let (title, about) = match self.flows.read(cx).service() {
                            MergeService::Github => {
                                ("Add to GitHub's merge queue", "GitHub picks the method")
                            }
                            MergeService::Zuse => {
                                ("Merge when ready", "Updated and merged in turn")
                            }
                        };
                        // The queue merges later, on its own.
                        let about = if self.merge_comment.read(cx).text().trim().is_empty() {
                            about
                        } else {
                            "Doesn't post your comment"
                        };
                        footer.push(
                            choice("pr-merge-queue", title, about.into(), true, false)
                                .on_click(cx.listener(|page, _, _, cx| {
                                    page.merge_menu = MergeMenu::Closed;
                                    page.keep_merge_comment(cx);
                                    page.flows.update(cx, |flows, cx| flows.queue(cx));
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    }
                    if can_defer {
                        let drills = [
                            armed.is_none().then_some((
                                "pr-merge-auto",
                                "Enable auto-merge",
                                "GitHub merges once checks pass",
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
                .mb(px(2.0))
                .px(px(8.0))
                .py(px(6.0))
                .min_h(px(36.0))
                // Concentric with the card: its radius less the 1px ring and
                // inset, drawn in the card's own ring color.
                .rounded(px(crate::popover::MENU_ITEM_RADIUS))
                .border_1()
                .border_color(if theme.floating_glass() {
                    theme.popover_glass_border()
                } else {
                    theme.border
                })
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
                    .w(px(220.0))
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

    /// Keep the menu's comment past the page and the menu closing, to be
    /// offered again if it never posts.
    fn keep_merge_comment(&self, cx: &gpui::App) -> Option<String> {
        let comment = self.merge_comment.read(cx).text().trim().to_owned();
        if comment.is_empty() {
            return None;
        }
        self.cache
            .borrow_mut()
            .merge_comments
            .insert((self.target.clone(), self.url.clone()), comment.clone());
        Some(comment)
    }

    /// Merge or arm auto-merge, then post the menu's comment once GitHub
    /// accepts. A refused or uncertain merge keeps the comment for later.
    pub(super) fn submit_merge(
        &mut self,
        update: zuse_protocol::ChangeRequestUpdate,
        cx: &mut Context<Self>,
    ) {
        // Kept before the merge goes out: it survives the page closing.
        self.merge_comment_outbox = self.keep_merge_comment(cx);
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
        self.age_with_date(detail).map(|(age, _)| age)
    }

    /// The last activity as a short age ("3 mo ago"), and its exact local
    /// time for the tooltip.
    fn age_with_date(&self, detail: &ChangeRequestDetail) -> Option<(String, Option<String>)> {
        let exact = |time: chrono::DateTime<chrono::Utc>| {
            time.with_timezone(&chrono::Local)
                .format("%-d %b %Y, %H:%M")
                .to_string()
        };
        self.preview
            .as_ref()
            .filter(|preview| preview.url == self.url)
            .map(|preview| {
                (
                    crate::pull_requests::short_relative_time(
                        preview.updated_at,
                        chrono::Utc::now(),
                    ),
                    Some(exact(preview.updated_at)),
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
                    .and_then(|time| chrono::DateTime::parse_from_rfc3339(time).ok())
                    .map(|time| {
                        let time = time.with_timezone(&chrono::Utc);
                        (
                            crate::pull_requests::short_relative_time(time, chrono::Utc::now()),
                            Some(exact(time)),
                        )
                    })
            })
    }

    /// The author's picture: the details' own, else the board row's (GitHub
    /// leaves it out of the details for app authors).
    fn author_avatar(&self, detail: &ChangeRequestDetail) -> Option<String> {
        detail.author.avatar_url.clone().or_else(|| {
            self.preview
                .as_ref()
                .filter(|preview| preview.url == self.url)
                .and_then(|preview| preview.author.avatar_url.clone())
        })
    }

    /// The header's facts for loaded details.
    pub(super) fn header_facts(&self, detail: &ChangeRequestDetail) -> HeaderFacts {
        HeaderFacts {
            title: detail.title.clone(),
            reference: Some(short_reference(&self.url, detail.number)),
            author: detail.author.login.clone(),
            author_avatar_url: self.author_avatar(detail),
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
    /// The overview. On a wide pane the status card stands in a column of
    /// its own beside the description; otherwise it follows the header.
    /// `composer` ends the reading column.
    pub(super) fn summary_body(
        &self,
        detail: &ChangeRequestDetail,
        theme: &Theme,
        composer: Option<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let (state_glyph, state_color, state_label) =
            state_style(&detail.state, detail.is_draft, theme);
        // The lifecycle as a tinted chip, then the short reference. Open,
        // draft and closed pull requests switch state from the chip's menu.
        let merged = detail.state.eq_ignore_ascii_case("merged");
        let switchable = !merged && !self.updating_pr;
        let chip = div()
            .id("pr-state-chip")
            .debug_selector(|| "pr-state-chip".into())
            .role(gpui::Role::Button)
            .aria_label(format!("State: {state_label}"))
            .aria_expanded(self.state_menu_open)
            .track_focus(&self.state_chip_focus.clone().tab_stop(switchable))
            .tab_index(if switchable { 0 } else { -1 })
            .flex_none()
            .h(px(STATE_CHIP_HEIGHT))
            .pl(px(7.0))
            .pr(px(if switchable { 6.0 } else { 8.0 }))
            .bg(theme.tint(state_color))
            .map(|el| crate::card::squircle(el, 5.0, theme.panel_bg(), None, theme))
            .flex()
            .items_center()
            .gap(px(4.0))
            .text_size(crate::typography::text_xs())
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(state_color)
            .child(
                crate::icons::icon(state_glyph)
                    .size(px(12.0))
                    .flex_none()
                    .text_color(state_color),
            )
            .child(state_label)
            .when(switchable, |el| {
                el.cursor_pointer()
                    .hover(|style| style.bg(theme.tint_hover(state_color)))
                    .child(
                        crate::icons::icon(crate::icons::ALT_ARROW_DOWN)
                            .size(px(10.0))
                            .text_color(state_color),
                    )
                    .on_click(cx.listener(|page, _, window, cx| {
                        page.state_menu_open = !page.state_menu_open;
                        page.more_open = false;
                        // Opened from the keyboard or not, focus moves into
                        // the menu so its choices are reachable.
                        if page.state_menu_open {
                            window.focus(&page.state_menu_focus, cx);
                        }
                        cx.notify();
                    }))
            });
        let state_menu = (self.state_menu_open && switchable).then(|| {
            use zuse_protocol::ChangeRequestUpdate as Update;
            let closed = detail.state.eq_ignore_ascii_case("closed");
            let current = if closed {
                "Closed"
            } else if detail.is_draft {
                "Draft"
            } else {
                "Open"
            };
            // What each choice asks GitHub for from the current state.
            let choices: [(&'static str, &'static str, Option<Update>); 3] = [
                (
                    "pr-state-draft",
                    "Draft",
                    (!closed && !detail.is_draft).then_some(Update::MarkDraft),
                ),
                (
                    "pr-state-open",
                    "Open",
                    if closed {
                        Some(Update::Reopen)
                    } else if detail.is_draft {
                        Some(Update::MarkReady)
                    } else {
                        None
                    },
                ),
                (
                    "pr-state-closed",
                    "Closed",
                    (!closed).then_some(Update::Close),
                ),
            ];
            gpui::deferred(
                crate::popover::popover_card(theme)
                    .id("pr-state-menu")
                    .debug_selector(|| "pr-state-menu".into())
                    .absolute()
                    .top_full()
                    .left_0()
                    .mt(px(4.0))
                    .w(px(140.0))
                    .p(px(4.0))
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .occlude()
                    .track_focus(&self.state_menu_focus)
                    .on_mouse_down_out(cx.listener(|page, _, _, cx| {
                        page.state_menu_open = false;
                        cx.notify();
                    }))
                    // Arrows and Tab move between the choices; Escape closes
                    // the menu and hands focus back to the chip.
                    .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, window, cx| {
                        match event.keystroke.key.as_str() {
                            "escape" => {
                                page.state_menu_open = false;
                                window.focus(&page.state_chip_focus, cx);
                                cx.notify();
                            }
                            "down" => window.focus_next(cx),
                            "up" => window.focus_prev(cx),
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
                    .children(choices.into_iter().map(|(id, label, update)| {
                        let selected = label == current;
                        let enabled = update.is_some();
                        // Each choice wears its own state's glyph and tint.
                        let (glyph, tint, _) = state_style(
                            match label {
                                "Draft" => "DRAFT",
                                "Closed" => "CLOSED",
                                _ => "OPEN",
                            },
                            false,
                            theme,
                        );
                        crate::popover::menu_row(theme, false, id)
                            .id(id)
                            .debug_selector(move || id.to_owned())
                            .role(gpui::Role::MenuItemRadio)
                            .aria_label(label)
                            .aria_selected(selected)
                            .h(px(26.0))
                            .px(px(6.0))
                            .py_0()
                            .gap(px(6.0))
                            .text_size(crate::typography::text_xs())
                            .when(!enabled && !selected, |el| el.opacity(0.45))
                            .child(
                                crate::icons::icon(glyph)
                                    .size(px(12.0))
                                    .flex_none()
                                    .text_color(tint),
                            )
                            .child(div().flex_1().min_w_0().child(label))
                            .when(selected, |el| {
                                el.child(
                                    crate::icons::icon(crate::icons::CHECK)
                                        .size(px(12.0))
                                        .text_color(theme.text_muted),
                                )
                            })
                            .when_some(update, |el, update| {
                                let keyed = update.clone();
                                el.cursor_pointer()
                                    .tab_index(0)
                                    .on_click(cx.listener(move |page, _, window, cx| {
                                        page.state_menu_open = false;
                                        window.focus(&page.state_chip_focus, cx);
                                        page.update_pr(update.clone(), cx);
                                    }))
                                    .on_key_down(cx.listener(
                                        move |page, event: &gpui::KeyDownEvent, window, cx| {
                                            if !matches!(
                                                event.keystroke.key.as_str(),
                                                "enter" | "space"
                                            ) {
                                                return;
                                            }
                                            cx.stop_propagation();
                                            page.state_menu_open = false;
                                            window.focus(&page.state_chip_focus, cx);
                                            page.update_pr(keyed.clone(), cx);
                                        },
                                    ))
                            })
                    })),
            )
            .with_priority(1)
        });
        let state_row = div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .child(chip)
                    .children(state_menu),
            )
            .child(
                div()
                    .id("pr-detail-reference")
                    .debug_selector(|| "pr-detail-reference".into())
                    .min_w_0()
                    .truncate()
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child(short_reference(&self.url, detail.number)),
            );

        let editable = self.edit_mode.is_none() && !self.updating_pr;
        let title = div()
            .min_w_0()
            .flex()
            .items_end()
            .gap(px(6.0))
            .child(
                div()
                    .min_w_0()
                    .child(page_title(detail.title.clone(), theme)),
            )
            .when(editable, |el| {
                el.child(
                    div()
                        .id("pr-edit-title-inline")
                        .debug_selector(|| "pr-edit-title-inline".into())
                        .role(gpui::Role::Button)
                        .aria_label("Edit title")
                        .tab_index(0)
                        .flex_none()
                        .mb(px(2.0))
                        .size(px(24.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.glass_hover()))
                        .tip("Edit title")
                        .child(
                            crate::icons::icon(crate::icons::PEN)
                                .size(px(14.0))
                                .text_color(theme.text_muted),
                        )
                        .on_click(
                            cx.listener(|page, _, window, cx| page.begin_title_edit(window, cx)),
                        ),
                )
            });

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
                    .text_color(theme.text_muted)
                    .hover(|style| style.text_color(theme.text))
                    .child(detail.head_ref_name.clone()),
            )
            .child(
                crate::icons::icon(crate::icons::ARROW_RIGHT)
                    .size(px(13.0))
                    .flex_none()
                    .text_color(theme.text_faint),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(theme.text_muted)
                    .child(detail.base_ref_name.clone()),
            )
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(copied.clone()));
            });
        let dot = || div().flex_none().text_color(theme.text_faint).child("·");
        let meta = div()
            .id("pr-detail-meta")
            .debug_selector(|| "pr-detail-meta".into())
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .text_size(crate::typography::text_sm())
            .child(super::super::pull_request_media::avatar_with_url(
                &detail.author.login,
                self.author_avatar(detail).as_deref(),
                "pr-author".into(),
                22.0,
                theme,
            ))
            .child(div().min_w_0().truncate().text_color(theme.text).child(
                if detail.author.login.is_empty() {
                    "Deleted account".to_owned()
                } else {
                    detail.author.login.clone()
                },
            ))
            .when_some(self.age_with_date(detail), |el, (age, exact)| {
                el.child(
                    div()
                        .id("pr-detail-age")
                        .flex_none()
                        .text_color(theme.text_muted)
                        .when_some(exact, |el, exact| el.tip(exact))
                        .child(age),
                )
            })
            .child(dot())
            .child(branch)
            .child(
                div()
                    .id("pr-header-changes")
                    .debug_selector(|| "pr-header-changes".into())
                    .flex_none()
                    .ml(px(4.0))
                    .when(!detail.files.is_empty(), |el| {
                        el.tip(files_label(detail.files.len()))
                    })
                    .child(super::code::counts(
                        detail.additions,
                        detail.deletions,
                        12.0,
                        theme,
                    )),
            );

        let header = div()
            .id("pr-detail-header")
            .debug_selector(|| "pr-detail-header".into())
            .min_w_0()
            .px(px(8.0))
            .flex()
            .flex_col()
            .gap(px(HEADER_GAP))
            .child(state_row)
            .when(self.edit_mode == Some(EditMode::Title), |el| {
                el.children(self.editor(theme, cx))
            })
            .when(self.edit_mode != Some(EditMode::Title), |el| {
                el.child(title)
            })
            .child(meta);

        let properties = self.status_card(detail, theme, cx);
        // No heading: the description reads straight on from the card, its
        // pencil showing on hover.
        let collapsed = false;
        let long = detail.body.len() > DESCRIPTION_LONG_BYTES
            || detail.body.lines().count() > DESCRIPTION_LONG_LINES;
        let clamped = long && !self.description_expanded;
        let editing_description = self.edit_mode == Some(EditMode::Description);
        let can_edit_description = self.edit_mode.is_none() && !self.updating_pr;
        let description = (!collapsed && !editing_description).then(|| {
            div()
                .id("pr-description-block")
                .relative()
                .group("pr-description-block")
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("pr-description")
                        .debug_selector(|| "pr-description".into())
                        .relative()
                        .px(px(8.0))
                        // Clear of the hover pencil in the corner.
                        .pr(px(36.0))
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
                .when(can_edit_description, |el| {
                    el.child(
                        div()
                            .absolute()
                            .top_0()
                            .right(px(4.0))
                            .opacity(0.0)
                            .group_hover("pr-description-block", |style| style.opacity(1.0))
                            .child(
                                action("pr-edit-details", "Edit description", theme).on_click(
                                    cx.listener(|page, _, window, cx| {
                                        page.begin_description_edit(window, cx)
                                    }),
                                ),
                            ),
                    )
                })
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

        // The conversation itself ends the Summary: comments, reviews and
        // inline threads in time order, rather than a preview of them.
        let activity_count = detail.activity_comments().count();
        let activity_section = (activity_count > 0 || detail.review_threads.is_none()).then(|| {
            let toggle = section_toggle(
                "pr-activity-toggle",
                "Activity".to_owned(),
                Some(activity_count),
                self.feedback_collapsed,
                theme,
            )
            .on_click(cx.listener(|page, _, _, cx| {
                page.feedback_collapsed = !page.feedback_collapsed;
                cx.notify();
            }));
            div()
                .id("pr-summary-activity")
                .debug_selector(|| "pr-summary-activity".into())
                .relative()
                .child(self.measure_activity(cx))
                .flex()
                .flex_col()
                .child(section_gap())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(toggle)
                        .when(!feedback_items(detail).is_empty(), |el| {
                            el.child(
                                div()
                                    .id("pr-add-all-feedback")
                                    .debug_selector(|| "pr-add-all-feedback".into())
                                    .role(gpui::Role::Button)
                                    .tab_index(0)
                                    .mr(px(8.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .text_size(crate::typography::text_xs())
                                    .text_color(theme.text_muted)
                                    .cursor_pointer()
                                    .hover(|style| style.text_color(theme.text))
                                    .tip("Add every open comment to the chat")
                                    .child(
                                        crate::icons::icon(crate::icons::PR_ADD_TO_CHAT)
                                            .size(px(13.0))
                                            .flex_none()
                                            .text_color(theme.text_muted),
                                    )
                                    .child("Add all to chat")
                                    .on_click(cx.listener(|page, _, window, cx| {
                                        if let Some(detail) = &page.detail {
                                            let context = all_feedback_context(detail, &page.url);
                                            window.dispatch_action(
                                                Box::new(AddPullRequestContext(context)),
                                                cx,
                                            );
                                        }
                                    })),
                            )
                        }),
                )
                .when(!self.feedback_collapsed, |el| {
                    el.child(self.activity_body(detail, theme, window, cx).mt(px(8.0)))
                })
        });

        let (inline_card, side_card) = if self.summary_is_wide() {
            (None, Some(properties))
        } else {
            // Inset like the header's text, so the card lines up with it.
            (Some(properties.mt(px(20.0)).mx(px(8.0))), None)
        };
        let reading = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(header)
            .children(inline_card)
            .child(div().h(px(20.0)).flex_none())
            .when(editing_description && !collapsed, |el| {
                el.child(div().px(px(8.0)).children(self.editor(theme, cx)))
            })
            .children(description)
            .children(self.stack_section(detail, theme, cx))
            .children(PullRequestFlowControl::footer(&self.flows, theme, cx))
            .children(self.zuse_review.clone())
            .children(activity_section)
            .children(composer);
        let overview = div()
            .id("pr-overview")
            .debug_selector(|| "pr-overview".into())
            .min_w_0()
            .flex();
        match side_card {
            None => overview.flex_col().child(reading),
            Some(card) => overview
                .items_start()
                .gap(px(SIDE_COLUMN_GAP))
                .child(reading)
                .child(
                    div()
                        .id("pr-side-column")
                        .debug_selector(|| "pr-side-column".into())
                        .w(px(SIDE_COLUMN))
                        .flex_none()
                        // Level with the title, below the state chip.
                        .pt(px(STATE_CHIP_HEIGHT + HEADER_GAP))
                        .child(card),
                ),
        }
    }

    /// Whether the pane is wide enough for the status card's own column.
    pub(super) fn summary_is_wide(&self) -> bool {
        self.page_width.is_some_and(|width| width >= WIDE_SUMMARY)
    }

    /// The pull request's state at a glance: one row each for comments,
    /// reviews, checks and whether it can merge. Rows with something to fix
    /// offer it; the checks row opens to list every check.
    fn status_card(
        &self,
        detail: &ChangeRequestDetail,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        use super::handoff::Handoff;
        let mark = |glyph: &'static str, color: gpui::Hsla| {
            crate::icons::icon(glyph)
                .size(px(STATUS_MARK))
                .flex_none()
                .text_color(color)
                .into_any_element()
        };
        // Labels give way first, so a row's pill always stays in the card.
        let label = |text: String| {
            div()
                .flex_shrink(1.0)
                .min_w_0()
                .truncate()
                .text_color(theme.text)
                .child(text)
        };
        let avatars = |prefix: &'static str, people: Vec<(String, Option<String>)>| {
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.0))
                .children(people.into_iter().take(3).enumerate().map(
                    move |(index, (login, url))| {
                        div()
                            .id(SharedString::from(format!("{prefix}-{index}")))
                            .flex_none()
                            .tip(login.clone())
                            .child(super::super::pull_request_media::avatar_with_url(
                                &login,
                                url.as_deref(),
                                format!("{prefix}-avatar-{index}").into(),
                                STATUS_AVATAR,
                                theme,
                            ))
                    },
                ))
        };

        // Comments: everyone who wrote; what is left to resolve is an icon
        // that names it on hover.
        let written = status_comments(detail);
        let comments = written.len();
        let comments_text = match comments {
            0 => "No comments yet".to_owned(),
            1 => "1 comment".to_owned(),
            n => format!("{n} comments"),
        };
        let mut writers: Vec<(String, Option<String>)> = Vec::new();
        for comment in &written {
            let login = &comment.author.login;
            if !login.is_empty() && !writers.iter().any(|(seen, _)| seen == login) {
                writers.push((login.clone(), comment.author.avatar_url.clone()));
            }
        }
        let comments_row = status_row(
            "pr-status-comments",
            mark(crate::icons::CHAT_FILLED, theme.text_muted),
            theme,
        )
        .cursor_pointer()
        .role(gpui::Role::Button)
        .tab_index(0)
        .aria_label(match unresolved_label(detail) {
            Some(unresolved) => format!("{comments_text}, {unresolved}"),
            None => comments_text.clone(),
        })
        .child(label(comments_text.clone()))
        .child(avatars("pr-commenter", writers))
        .when_some(unresolved_label(detail), |el, unresolved| {
            el.child(
                div()
                    .id("pr-unresolved-threads")
                    .debug_selector(|| "pr-unresolved-threads".into())
                    .flex_none()
                    .tip(unresolved)
                    .child(
                        crate::icons::icon(crate::icons::ALERT_CIRCLE_FILLED)
                            .size(px(14.0))
                            .text_color(theme.warning),
                    ),
            )
        })
        .child(div().flex_1())
        .when(super::open_feedback_count(detail) > 0, |el| {
            el.child(self.fix_pill(Handoff::AddressFeedback, comments_text, detail, theme))
        })
        .on_click(cx.listener(|page, _, _, cx| page.reveal_activity(cx)));

        // Reviews: the decision, and who weighed in (the author excluded).
        let mut reviewers: Vec<(String, Option<String>)> = Vec::new();
        for review in &detail.reviews {
            let login = &review.author.login;
            if !login.is_empty()
                && !login.eq_ignore_ascii_case(&detail.author.login)
                && !reviewers.iter().any(|(seen, _)| seen == login)
            {
                reviewers.push((login.clone(), review.author.avatar_url.clone()));
            }
        }
        let decision = detail.review_decision.to_ascii_uppercase();
        let (review_glyph, review_color, review_label) = match decision.as_str() {
            "APPROVED" => (
                crate::icons::CHECK_CIRCLE_FILLED,
                theme.success,
                "Approved".to_owned(),
            ),
            "CHANGES_REQUESTED" => (
                crate::icons::ALERT_CIRCLE_FILLED,
                theme.warning,
                "Changes requested".to_owned(),
            ),
            "REVIEW_REQUIRED" => (
                crate::icons::HALF_CIRCLE_FILLED,
                theme.warning,
                "Waiting for approval".to_owned(),
            ),
            // GitHub reported no decision: nothing is known to be required.
            _ if reviewers.is_empty() => (
                crate::icons::HALF_CIRCLE_FILLED,
                theme.text_muted,
                "No reviews yet".to_owned(),
            ),
            _ => (
                crate::icons::HALF_CIRCLE_FILLED,
                theme.text_muted,
                review_decision(&detail.review_decision, theme)
                    .map(|(label, _)| label)
                    .or_else(|| {
                        detail
                            .reviews
                            .last()
                            .map(|review| status_style(&review.state).0)
                    })
                    .unwrap_or_else(|| "Reviewed".to_owned()),
            ),
        };
        let can_edit = self.edit_mode.is_none() && !self.updating_pr;
        let reviewers_open = self.edit_mode == Some(EditMode::Reviewers);
        let reviews_row = status_row("pr-review-summary", mark(review_glyph, review_color), theme)
            .cursor_pointer()
            .role(gpui::Role::Button)
            .tab_index(0)
            .aria_label(format!("Reviews, {review_label}"))
            .child(label(review_label))
            .child(avatars("pr-reviewer", reviewers))
            .child(div().flex_1())
            .when(can_edit || reviewers_open, |el| {
                el.child(
                    div()
                        .relative()
                        .flex_none()
                        .child(
                            crate::card::icon_button(
                                "pr-reviewers-more",
                                crate::icons::MORE_HORIZONTAL,
                                theme,
                            )
                            .debug_selector(|| "pr-reviewers-more".into())
                            .size(px(STATUS_CONTROL))
                            .tip("Request a review")
                            .aria_label("Request a review")
                            .aria_expanded(reviewers_open)
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .on_click(cx.listener(
                                move |page, _, window, cx| {
                                    cx.stop_propagation();
                                    if reviewers_open {
                                        page.edit_mode = None;
                                        cx.notify();
                                    } else {
                                        page.begin_reviewers_edit(window, cx);
                                    }
                                },
                            )),
                        )
                        .children(reviewers_open.then(|| {
                            crate::popover::anchored_menu_below_end(
                                "pr-reviewers-menu",
                                self.reviewers_menu(detail, theme, cx),
                                None,
                            )
                        })),
                )
            })
            .on_click(cx.listener(|page, _, _, cx| page.reveal_activity(cx)));

        // Checks: the rollup, opening to the list.
        let ci_state = Facts::from_detail(detail).assess().ci.state;
        let total = detail.status_check_rollup.len();
        let failing = super::failing_check_count(detail);
        let checks_label = if total > 0 && ci_state == CiState::Passed {
            match total {
                1 => "1 passing check".to_owned(),
                n => format!("{n} passing checks"),
            }
        } else {
            checks_text(detail, ci_state)
        };
        let checks_mark = match ci_state {
            CiState::Pending => {
                crate::loaders::retro_loader("pr-checks-running", STATUS_MARK, theme.loader_glyph())
            }
            CiState::Failed => mark(crate::icons::CLOSE_CIRCLE_FILLED, theme.danger),
            CiState::Passed => mark(crate::icons::CHECK_CIRCLE_FILLED, theme.success),
            _ => mark(crate::icons::HALF_CIRCLE_FILLED, theme.text_muted),
        };
        let expanded = self.checks_expanded;
        let checks_row = div()
            .id("pr-checks")
            .debug_selector(|| "pr-checks".into())
            .flex()
            .flex_col()
            .child(
                status_row("pr-checks-toggle", checks_mark, theme)
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .tab_index(0)
                    .aria_label(format!("Checks, {checks_label}"))
                    .aria_expanded(expanded)
                    .child(label(checks_label))
                    .child(
                        crate::icons::icon(if expanded {
                            crate::icons::ALT_ARROW_UP
                        } else {
                            crate::icons::ALT_ARROW_DOWN
                        })
                        .size(px(12.0))
                        .flex_none()
                        .text_color(theme.text_muted),
                    )
                    .child(div().flex_1())
                    // The aggregate can fail with no failing row returned;
                    // the repair brief copes with missing check details.
                    .when(failing > 0 || ci_state == CiState::Failed, |el| {
                        el.child(self.fix_pill(
                            Handoff::FixChecks,
                            match failing {
                                0 => "CI failing".to_owned(),
                                1 => "1 failing check".to_owned(),
                                n => format!("{n} failing checks"),
                            },
                            detail,
                            theme,
                        ))
                    })
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.checks_expanded = !page.checks_expanded;
                        cx.notify();
                    })),
            )
            .when(expanded, |el| {
                let mut ordered: Vec<_> = detail.status_check_rollup.iter().collect();
                ordered.sort_by_key(|check| check_rank(&check_status(check)));
                el.child(
                    div()
                        .id("pr-checks-list")
                        .debug_selector(|| "pr-checks-list".into())
                        // The names line up under the row's label.
                        .pl(px(STATUS_LABEL_INSET - 8.0))
                        .pr(px(8.0))
                        .pb(px(8.0))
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
                        ),
                )
            });

        // Merging: what stands in the way, or the settled outcome. A blocker
        // the checks or reviews row already shows isn't repeated.
        let auto_merging =
            detail.state.eq_ignore_ascii_case("open") && detail.auto_merge_request.is_some();
        let conflicting = detail.mergeable.eq_ignore_ascii_case("CONFLICTING");
        let merge_row = match mergeability(detail) {
            Some((text, _))
                if matches!(
                    text,
                    "CI failing" | "Waiting on checks" | "Changes requested"
                ) =>
            {
                None
            }
            Some((text, tone)) => {
                let (glyph, color) = match tone {
                    Tone::Good => (crate::icons::CHECK_CIRCLE_FILLED, theme.success),
                    Tone::Bad => (crate::icons::CLOSE_CIRCLE_FILLED, theme.danger),
                    Tone::Warning | Tone::Muted => {
                        (crate::icons::HALF_CIRCLE_FILLED, theme.text_muted)
                    }
                };
                Some(
                    status_row("pr-mergeability", mark(glyph, color), theme)
                        .aria_label(text)
                        .child(label(if auto_merging {
                            format!("{text}, auto-merge on")
                        } else {
                            text.to_owned()
                        }))
                        .child(div().flex_1())
                        // Not while a chat is on it: a second agent would
                        // work on the same conflict.
                        .when(conflicting && !self.flows.read(cx).resolving(), |el| {
                            el.child(self.fix_pill(
                                Handoff::ResolveConflicts,
                                "Merge conflicts".to_owned(),
                                detail,
                                theme,
                            ))
                        }),
                )
            }
            None => {
                let (glyph, color, state) = state_style(&detail.state, detail.is_draft, theme);
                Some(
                    status_row("pr-mergeability", mark(glyph, color), theme)
                        .aria_label(state)
                        .child(label(state.to_owned())),
                )
            }
        };

        let open = detail.state.eq_ignore_ascii_case("open");
        let queued = open && self.flows.read(cx).queued();
        let queue_row = self
            .flows
            .read(cx)
            .queue_line()
            // Merged, the row above says so as soon as the page has read it.
            .filter(|(_, tone, _)| open || *tone != FlowTone::Merged)
            .map(|(text, tone, reason)| {
                let glyph = match tone {
                    FlowTone::Merged => crate::icons::GIT_MERGE,
                    _ => crate::icons::CLOCK_CIRCLE,
                };
                status_row(
                    "pr-merge-queue-status",
                    mark(glyph, tone.color(theme)),
                    theme,
                )
                .aria_label(text.clone())
                .when_some(reason, |el, reason| el.tip(reason))
                .child(label(text))
                .child(div().flex_1())
                .children(PullRequestFlowControl::remove_button(
                    &self.flows,
                    theme,
                    cx,
                ))
            });

        let divider = || crate::card::card_divider(STATUS_PAD_X, theme);
        crate::card::card_base(theme)
            .id("pr-properties")
            .debug_selector(|| "pr-properties".into())
            // A soft grey lift off the page, so the card reads as one
            // object rather than an outline.
            .bg(status_card_fill(theme))
            .py(px(2.0))
            .child(comments_row)
            .child(divider())
            .child(reviews_row)
            .child(divider())
            .child(checks_row)
            // Its turn in the queue decides when it merges.
            .when_some(merge_row.filter(|_| !queued), |el, row| {
                el.child(divider()).child(row)
            })
            .when_some(queue_row, |el, row| el.child(divider()).child(row))
            // Auto-fix acts on the rows above: last, as what happens next.
            .when_some(self.watch_control.clone(), |el, control| {
                el.child(divider()).child(
                    status_row(
                        "pr-status-auto-fix",
                        mark(crate::icons::PR_REPAIR, theme.text_muted),
                        theme,
                    )
                    .child(div().flex_none().text_color(theme.text).child("Auto-fix"))
                    .child(div().flex_1().min_w_0().child(control)),
                )
            })
            // Last, over the rows' hover washes.
            .children(crate::card::card_corners(theme))
    }

    /// Request a review: a search over the people who can review here (the
    /// repository's assignable users and everyone on the conversation), one
    /// click to ask each; Enter asks whoever is typed.
    fn reviewers_menu(
        &self,
        detail: &ChangeRequestDetail,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let query = self
            .edit_reviewers
            .read(cx)
            .text()
            .trim()
            .trim_start_matches('@')
            .to_ascii_lowercase();
        let reviewed: Vec<&str> = detail
            .reviews
            .iter()
            .map(|review| review.author.login.as_str())
            .collect();
        let mut people: Vec<(String, Option<String>)> = Vec::new();
        let mut add = |login: &str, avatar: Option<&String>| {
            if !login.is_empty()
                && !login.starts_with("app/")
                && !login.ends_with("[bot]")
                && !login.eq_ignore_ascii_case(&detail.author.login)
                && !people
                    .iter()
                    .any(|(seen, _)| seen.eq_ignore_ascii_case(login))
            {
                people.push((login.to_owned(), avatar.cloned()));
            }
        };
        for person in &detail.mentionable {
            add(&person.login, person.avatar_url.as_ref());
        }
        for comment in detail.reviews.iter().chain(&detail.comments) {
            add(&comment.author.login, comment.author.avatar_url.as_ref());
        }
        let matches: Vec<_> = people
            .into_iter()
            .filter(|(login, _)| query.is_empty() || login.to_ascii_lowercase().contains(&query))
            .take(8)
            .collect();
        let rows = matches
            .into_iter()
            .enumerate()
            .map(|(ix, (login, avatar))| {
                let done = reviewed
                    .iter()
                    .any(|seen| seen.eq_ignore_ascii_case(&login));
                let asked = login.clone();
                crate::popover::picker_row(theme, false, false, format!("pr-reviewer-{login}"))
                    .id(("pr-reviewer-option", ix))
                    .h(px(REVIEWER_ROW_HEIGHT))
                    .min_h(px(REVIEWER_ROW_HEIGHT))
                    .flex_none()
                    .text_size(crate::typography::text_xs())
                    .role(gpui::Role::Button)
                    .tab_index(0)
                    .aria_label(format!("Request a review from {login}"))
                    .child(super::super::pull_request_media::avatar_with_url(
                        &login,
                        avatar.as_deref(),
                        format!("pr-reviewer-avatar-{ix}").into(),
                        18.0,
                        theme,
                    ))
                    .child(div().flex_1().min_w_0().truncate().child(login.clone()))
                    .when(done, |el| {
                        el.child(
                            crate::icons::icon(crate::icons::CHECK)
                                .size(px(12.0))
                                .text_color(theme.text_muted),
                        )
                    })
                    .on_click(cx.listener(move |page, _, _, cx| {
                        cx.stop_propagation();
                        page.update_pr(
                            zuse_protocol::ChangeRequestUpdate::AddReviewers {
                                reviewers: vec![asked.clone()],
                            },
                            cx,
                        );
                    }))
            });
        let rows: Vec<_> = rows.collect();
        // Sized outright: inside the anchored layer the card's height
        // otherwise resolves against the zero-size anchor and collapses.
        // Ring, insets, the search row (its -inset top, 2px bottom), the gap,
        // then the rows or the hint.
        let body = if rows.is_empty() {
            REVIEWER_HINT_HEIGHT
        } else {
            rows.len() as f32 * REVIEWER_ROW_HEIGHT
                + (rows.len() - 1) as f32 * crate::popover::MENU_GAP
        };
        let card_height = 2.0
            + 2.0 * crate::popover::CARD_INSET
            + (34.0 - crate::popover::CARD_INSET + 2.0)
            + crate::popover::MENU_GAP
            + body;
        crate::popover::popover_card(theme)
            .id("pr-reviewers-card")
            .debug_selector(|| "pr-reviewers-card".into())
            .w(px(240.0))
            .h(px(card_height))
            .flex()
            .flex_col()
            .occlude()
            .on_mouse_down_out(cx.listener(|page, _, _, cx| {
                if page.edit_mode == Some(EditMode::Reviewers) && !page.updating_pr {
                    page.edit_mode = None;
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    page.edit_mode = None;
                    cx.notify();
                }
            }))
            .child(
                crate::popover::search_row(theme)
                    .mb(px(2.0))
                    .h(px(34.0))
                    .text_size(crate::typography::text_xs())
                    // Enter requests what's typed only from the search box
                    // (it bubbles here from the input); Enter on a person's
                    // row activates that row instead.
                    .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, _, cx| {
                        if event.keystroke.key != "enter" || event.keystroke.modifiers.modified() {
                            return;
                        }
                        let reviewers: Vec<String> = page
                            .edit_reviewers
                            .read(cx)
                            .text()
                            .split([',', ' '])
                            .map(|entry| entry.trim().trim_start_matches('@'))
                            .filter(|entry| !entry.is_empty())
                            .map(str::to_owned)
                            .collect();
                        if reviewers.is_empty() {
                            return;
                        }
                        cx.stop_propagation();
                        page.update_pr(
                            zuse_protocol::ChangeRequestUpdate::AddReviewers { reviewers },
                            cx,
                        );
                    }))
                    .child(div().flex_1().min_w_0().child(self.edit_reviewers.clone())),
            )
            .when(rows.is_empty(), |el| {
                el.child(
                    div()
                        .flex_none()
                        .h(px(REVIEWER_HINT_HEIGHT))
                        .flex()
                        .items_center()
                        .px(px(8.0))
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .child(if query.is_empty() {
                            "Type a GitHub username or team, then Enter"
                        } else {
                            "Press Enter to request a review"
                        }),
                )
            })
            .children(rows)
            .when(self.updating_pr, |el| el.opacity(0.6))
            .into_any_element()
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
        // The last one of a merging stack is no longer stacked on anything.
        let alone = [zuse_protocol::ChangeRequestStackEntry {
            number: detail.number,
            title: detail.title.clone(),
            url: detail.url.clone(),
            head_ref_name: detail.head_ref_name.clone(),
            base_ref_name: detail.base_ref_name.clone(),
            is_draft: detail.is_draft,
        }];
        let stack = if detail.stack.is_empty() {
            &alone[..]
        } else {
            &detail.stack[..]
        };
        let flows = self.flows.read(cx);
        let rows = flows.stack_rows(stack);
        let position = rows
            .iter()
            .position(|row| row.pull.number == detail.number)?;
        // Places count from the bottom, those already merged included.
        let count = rows.len();
        // Left alone once those below it merged, it can still need a restack
        // until it is merged or closed itself.
        let open = detail.state.eq_ignore_ascii_case("open");
        if count < 2 && !(open && flows.restack_pending()) {
            return None;
        }
        // An open one whose base just merged names that branch for a moment.
        let trunk = flows
            .trunk()
            .filter(|_| count < 2 || rows.iter().any(|row| row.merged))
            .unwrap_or(&stack.last()?.base_ref_name)
            .to_owned();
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
        let rows = rows.iter().enumerate().map(|(ix, row)| {
            let (entry, current) = (&row.pull, ix == position);
            let url = entry.url.clone();
            let device = device.clone();
            let state = if row.merged {
                "MERGED"
            } else if current {
                detail.state.as_str()
            } else {
                "OPEN"
            };
            let (glyph, color, _) = state_style(state, entry.is_draft, theme);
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
                                .id("title")
                                .truncate()
                                .text_size(crate::typography::text_sm())
                                .text_color(if current {
                                    theme.text_strong
                                } else {
                                    theme.text
                                })
                                .tip(entry.title.clone())
                                .child(SensitiveText::new(entry.title.clone())),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(crate::typography::text_xs())
                                .text_color(theme.text_muted)
                                .child(if entry.head_ref_name.is_empty() {
                                    format!("#{}", entry.number)
                                } else {
                                    format!("#{} · {}", entry.number, entry.head_ref_name)
                                }),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .pt(px(2.0))
                        .text_size(crate::typography::text_xs())
                        .map(|el| match self.flows.read(cx).status(&entry.url) {
                            Some((label, tone)) => el.text_color(tone.color(theme)).child(label),
                            None => el
                                .text_color(theme.text_muted)
                                .child(format!("{}/{count}", count - ix)),
                        }),
                )
                .into_any_element()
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
                        .gap(px(8.0))
                        .child("Stack")
                        .child(
                            div()
                                .flex_1()
                                .text_size(crate::typography::text_xs())
                                .child(format!("{} of {count}", count - position)),
                        )
                        .child(PullRequestFlowControl::stack_actions(
                            &self.flows,
                            detail.stack.len() > 1,
                            theme,
                            cx,
                        )),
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
            StatusTone::Positive => (
                crate::icons::CHECK_CIRCLE_FILLED,
                theme.success,
                theme.text_muted,
            ),
            StatusTone::Warning => (glyph, theme.warning, theme.text_muted),
            StatusTone::Negative => (
                crate::icons::CLOSE_CIRCLE_FILLED,
                theme.danger,
                theme.danger,
            ),
            StatusTone::Neutral | StatusTone::Merged => (
                crate::icons::HALF_CIRCLE_FILLED,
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
            .min_h(px(28.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(if tone == StatusTone::Warning {
                crate::loaders::retro_loader(
                    format!("pr-check-running-{index}"),
                    14.0,
                    theme.loader_glyph(),
                )
            } else {
                crate::icons::icon(glyph)
                    .size(px(14.0))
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
                    .text_size(crate::typography::text_sm())
                    .child(name.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(crate::typography::text_sm())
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

/// The status card's metrics: its row gutter, mark size, and where labels
/// start (the gutter, the mark and the gap after it).
const STATUS_PAD_X: f32 = 14.0;
const STATUS_MARK: f32 = 14.0;
const STATUS_MARK_GAP: f32 = 10.0;
const STATUS_LABEL_INSET: f32 = STATUS_PAD_X + STATUS_MARK + STATUS_MARK_GAP;
/// A row's height, and the controls (Fix, More) that sit in it.
const STATUS_ROW_HEIGHT: f32 = 38.0;
pub(super) const STATUS_CONTROL: f32 = 24.0;
/// The reviewers popover's rows and its empty-state hint.
const REVIEWER_ROW_HEIGHT: f32 = 30.0;
const REVIEWER_HINT_HEIGHT: f32 = 28.0;
const STATUS_AVATAR: f32 = 18.0;

/// The status card's fill: the page lifted a step toward grey.
pub(crate) fn status_card_fill(theme: &Theme) -> gpui::Hsla {
    if theme.is_glass() {
        theme.ink(0.05)
    } else {
        theme.panel_bg().blend(theme.ink(0.045))
    }
}

/// One row of the status card: a mark, then whatever the caller adds.
fn status_row(id: &'static str, mark: AnyElement, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .min_w_0()
        .min_h(px(STATUS_ROW_HEIGHT))
        .px(px(STATUS_PAD_X))
        .py(px(4.0))
        .flex()
        .items_center()
        .gap(px(STATUS_MARK_GAP))
        .text_size(crate::typography::text_sm())
        .hover(|style| style.bg(theme.card_row_hover()))
        .child(
            div()
                .size(px(STATUS_MARK))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(mark),
        )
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
        .h(px(28.0))
        .px(px(8.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(crate::typography::text_sm())
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme.text)
        .cursor_pointer()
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
    use crate::pull_request_test_support as fixture;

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
    fn bare_reviews_are_not_counted_as_comments() {
        let comment = |body: &str| zuse_protocol::ChangeRequestComment {
            body: body.into(),
            ..Default::default()
        };
        let detail = ChangeRequestDetail {
            comments: vec![comment("Rebased on main")],
            reviews: vec![comment(""), comment("Looks good")],
            review_threads: Some(vec![zuse_protocol::ChangeRequestReviewThread {
                comments: vec![comment("Check the limit")],
                ..Default::default()
            }]),
            ..Default::default()
        };
        let bodies: Vec<_> = status_comments(&detail)
            .into_iter()
            .map(|comment| comment.body.as_str())
            .collect();
        assert_eq!(bodies, ["Rebased on main", "Looks good", "Check the limit"]);
    }

    #[test]
    fn the_checks_headline_follows_the_aggregate_over_a_partial_list() {
        let detail = with_check("COMPLETED", "SUCCESS");
        assert_eq!(checks_text(&detail, CiState::Passed), "All 1 passed");
        assert_eq!(checks_text(&detail, CiState::Failed), "CI failing");
        assert_eq!(checks_text(&detail, CiState::Pending), "Checks running");
        let skipped = with_check("COMPLETED", "SKIPPED");
        assert_eq!(checks_text(&skipped, CiState::Skipped), "Checks skipped");
    }

    /// Hosts the page and keeps the chips its Fix pills stage.
    struct FixHost {
        page: Entity<PullRequestDetailPage>,
        staged: Vec<crate::context_items::ContextItem>,
    }

    impl Render for FixHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .on_action(cx.listener(|host, action: &StagePullRequestContext, _, _| {
                    host.staged.push(action.0.clone())
                }))
                .child(self.page.clone())
        }
    }

    #[gpui::test]
    fn status_card_fixes_stage_chips_and_moves_aside_on_wide_panes(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;
        fixture::init(cx);
        let (host, cx) = cx.add_window_view(|window, cx| {
            let mut detail = with_check("COMPLETED", "FAILURE");
            detail.number = 7;
            detail.mergeable = "CONFLICTING".into();
            let url = "https://github.com/acme/app/pull/7";
            let cache = Rc::new(RefCell::new(PullRequestCache::default()));
            cache.borrow_mut().put(
                None,
                url.into(),
                DetailSnapshot {
                    discussion_loaded: true,
                    activity: Vec::new(),
                    detail,
                    body: crate::markdown::parse_full(""),
                    fetched: Instant::now(),
                    detail_fetched: Some(Instant::now()),
                    diff: None,
                    diff_refresh_owed: false,
                },
            );
            let state = fixture::state(cx, None);
            let page = cx.new(|cx| {
                PullRequestDetailPage::new(state, url.into(), None, cache, None, window, cx)
            });
            FixHost {
                page,
                staged: Vec::new(),
            }
        });
        cx.simulate_resize(gpui::size(px(700.0), px(1200.0)));
        for _ in 0..2 {
            cx.run_until_parked();
            cx.update(|window, cx| crate::draw_test(window, cx));
        }
        // Narrow: the card follows the header.
        assert!(cx.debug_bounds("pr-side-column").is_none());
        assert!(cx.debug_bounds("pr-mergeability").is_some());
        for selector in ["pr-fix-checks", "pr-fix-conflicts"] {
            let fix = cx.debug_bounds(selector).expect(selector);
            cx.simulate_click(fix.center(), gpui::Modifiers::default());
            cx.run_until_parked();
        }
        host.read_with(cx, |host, cx| {
            let labels: Vec<_> = host.staged.iter().map(|item| item.label.as_str()).collect();
            assert_eq!(labels, ["1 failing check", "Merge conflicts"]);
            assert!(host.staged.iter().all(|item| item.body.contains("PR #7")));
            // Fix stages the chip; it never opens the checks list.
            assert!(!host.page.read(cx).checks_expanded);
        });

        // The state chip opens its menu of states.
        let chip = cx.debug_bounds("pr-state-chip").unwrap();
        cx.simulate_click(chip.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        for selector in ["pr-state-draft", "pr-state-open", "pr-state-closed"] {
            assert!(cx.debug_bounds(selector).is_some(), "{selector}");
        }
        // Focus moved into the menu; Escape closes it and returns to the chip.
        let page = host.read_with(cx, |host, _| host.page.clone());
        assert!(cx.update(|window, cx| page.read(cx).state_menu_focus.is_focused(window)));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(cx.debug_bounds("pr-state-menu").is_none());
        assert!(cx.update(|window, cx| page.read(cx).state_chip_focus.is_focused(window)));

        // Wide: the card stands in its own column beside the reading column.
        cx.simulate_resize(gpui::size(px(1300.0), px(1200.0)));
        for _ in 0..2 {
            cx.run_until_parked();
            cx.update(|window, cx| crate::draw_test(window, cx));
        }
        let side = cx.debug_bounds("pr-side-column").expect("side column");
        let card = cx.debug_bounds("pr-properties").unwrap();
        let title = cx.debug_bounds("pr-detail-title").unwrap();
        assert!(side.contains(&card.center()));
        assert!(card.left() > title.right() || card.left() > title.left() + px(400.0));
    }
}
