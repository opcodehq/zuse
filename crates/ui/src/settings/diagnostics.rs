//! Settings → Diagnostics: what Zuse is running on one computer right now,
//! what went wrong lately, and the checks of `zuse doctor`.

mod chart;
mod collector;

use crate::localization::{localizer, message as tr};
use crate::tooltip::TooltipExt as _;
use gpui::{AnyElement, App, ClipboardItem, Context, Entity, Task, Window, div, prelude::*, px};
use std::collections::HashSet;
use std::time::{Duration, Instant};
use zuse_i18n::messages::{self as msg, diagnostics as text, telemetry as export};
use zuse_protocol::doctor::{Check, Report, Status};
use zuse_protocol::running::{ChatName, Item, Kind, RunError, Running, StopRequest, Stopped};
use zuse_rpc::{RpcError, methods};
use zuse_viewport::privacy::SensitiveText;

use super::storage::size;
use super::widgets::{self, ActionTone};
use crate::icons;
use crate::popover::{self, Loadable};
use crate::state::AppState;
use crate::theme::Theme;
use chart::{Chart, Charts, Owner, draw};
use collector::Collector;

/// Between two measurements while the page is on screen.
const PACE: Duration = Duration::from_secs(2);
/// Failed runs come from files, so they are read less often.
const ERRORS_PACE: Duration = Duration::from_secs(30);

/// A stop that waits for the person's answer.
#[derive(Clone, Debug, PartialEq)]
struct Asked {
    id: String,
    name: String,
    why: Stopped,
}

pub struct DiagnosticsPage {
    state: Entity<AppState>,
    scroll: widgets::PageScroll,
    running: Loadable<Running>,
    charts: Charts,
    errors: Vec<RunError>,
    checks: Loadable<Report>,
    collector: Entity<Collector>,
    /// The checks that are fine are listed too.
    all_checks: bool,
    stopping: HashSet<String>,
    asked: Option<Asked>,
    /// Why the last stop failed.
    failed: Option<String>,
    /// Drawn since the last measurement. Nothing is measured for a page
    /// nobody sees: the next drawing starts it again.
    seen: bool,
    watch: Option<Task<()>>,
    checking: Option<Task<()>>,
}

fn problem(error: RpcError, cx: &App) -> String {
    match error {
        RpcError::UnknownMethod(_) => tr(cx, text::outdated),
        error => error.to_string(),
    }
}

/// What `cpu` (percent of one processor) is of the whole computer.
fn share(cpu: f32, processors: usize) -> String {
    let share = cpu / processors.max(1) as f32;
    if (0.05..9.95).contains(&share) {
        format!("{share:.1}%")
    } else {
        format!("{share:.0}%")
    }
}

fn kind_label(kind: Kind, cx: &App) -> String {
    match kind {
        Kind::Zuse => tr(cx, text::kind_zuse),
        Kind::Agent => tr(cx, text::kind_agent),
        Kind::McpServer => tr(cx, text::kind_mcp_server),
        Kind::Tool => tr(cx, text::kind_tool),
        Kind::Terminal => tr(cx, text::kind_terminal),
        Kind::DevServer => tr(cx, text::kind_dev_server),
        Kind::Other => tr(cx, text::kind_other),
    }
}

fn kind_icon(kind: Kind) -> &'static str {
    match kind {
        Kind::Zuse | Kind::Other => icons::MONITOR,
        Kind::Agent => icons::AGENT,
        Kind::McpServer => icons::REMOTE_SERVER,
        Kind::Tool => icons::COMMAND,
        Kind::Terminal => icons::TERMINAL,
        Kind::DevServer => icons::GLOBE,
    }
}

fn chat_title(chat: &ChatName, cx: &App) -> String {
    chat.title
        .clone()
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| tr(cx, text::untitled))
}

/// The report as text to paste somewhere, one check a line.
fn plain(report: &Report) -> String {
    let mut lines = vec![format!(
        "Zuse {} ({} {})",
        report.version, report.os, report.arch
    )];
    lines.extend(report.checks.iter().map(|check| {
        let mark = match check.status {
            Status::Fine => "✓",
            Status::Warning => "!",
            Status::Problem => "✗",
        };
        let line = format!("{mark} {}: {}", check.title, check.detail);
        match &check.fix {
            Some(fix) => format!("{line} ({fix})"),
            None => line,
        }
    }));
    lines.join("\n")
}

impl DiagnosticsPage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let collector = cx.new(|cx| Collector::new(state.clone(), cx));
        let mut page = Self {
            state,
            collector,
            scroll: widgets::PageScroll::default(),
            running: Loadable::Loading,
            charts: Charts::default(),
            errors: Vec::new(),
            checks: Loadable::Loading,
            all_checks: false,
            stopping: HashSet::new(),
            asked: None,
            failed: None,
            seen: false,
            watch: None,
            checking: None,
        };
        page.check(cx);
        page
    }

    /// Whether this page reads from `state`'s computer.
    pub(crate) fn shows(&self, state: &Entity<AppState>) -> bool {
        self.state == *state
    }

    /// Shown again: a question left open is over, and what was wrong may be
    /// fixed. Measuring starts with the drawing.
    pub(crate) fn on_visit(&mut self, cx: &mut Context<Self>) {
        self.asked = None;
        self.failed = None;
        self.check(cx);
    }

    /// Escape closes the dialog before it closes Settings.
    pub(crate) fn dismiss_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.asked.take().is_some();
        if open {
            cx.notify();
        }
        open
    }

    /// Measure until the page is no longer drawn.
    fn watch(&mut self, cx: &mut Context<Self>) {
        if self.watch.is_some() {
            return;
        }
        self.watch = Some(cx.spawn(async move |this, cx| {
            let mut errors_read: Option<Instant> = None;
            loop {
                let Ok(engine) = this.update(cx, |page, cx| page.state.read(cx).engine().cloned())
                else {
                    return;
                };
                let now = match &engine {
                    Some(engine) => {
                        let params = serde_json::json!({});
                        let now = engine
                            .client()
                            .call_as(methods::RUNNING_NOW, params.clone())
                            .await;
                        if now.is_ok() && errors_read.is_none_or(|at| at.elapsed() >= ERRORS_PACE) {
                            errors_read = Some(Instant::now());
                            let errors = engine
                                .client()
                                .call_as(methods::RECENT_ERRORS, params)
                                .await;
                            if let Ok(errors) = errors {
                                this.update(cx, |page, cx| {
                                    page.errors = errors;
                                    page.collector.update(cx, Collector::refresh);
                                })
                                .ok();
                            }
                        }
                        Some(now)
                    }
                    None => None,
                };
                if this.update(cx, |page, cx| page.measured(now, cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(PACE).await;
                let on = this.update(cx, |page, _| {
                    if !page.seen {
                        page.watch = None;
                    }
                    page.seen
                });
                if !on.unwrap_or(false) {
                    return;
                }
            }
        }));
    }

    fn measured(&mut self, now: Option<Result<Running, RpcError>>, cx: &mut Context<Self>) {
        self.running = match now {
            Some(Ok(running)) => {
                self.charts.add(&running, Instant::now());
                self.stopping
                    .retain(|id| running.items.iter().any(|item| item.id == *id));
                Loadable::Ready(running)
            }
            Some(Err(error)) => Loadable::Error(problem(error, cx)),
            None => Loadable::Error(tr(cx, text::offline)),
        };
        self.seen = false;
        cx.notify();
    }

    /// Run the checks of `zuse doctor` on the computer, in the app's language.
    fn check(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            self.checks = Loadable::Error(tr(cx, text::offline));
            cx.notify();
            return;
        };
        let language = localizer(cx).locale().code();
        self.checking = Some(cx.spawn(async move |this, cx| {
            let params = serde_json::json!({ "language": language });
            let report = engine.client().call_as(methods::EXAMINE, params).await;
            this.update(cx, |page, cx| {
                page.checking = None;
                page.checks = match report {
                    Ok(report) => Loadable::Ready(report),
                    Err(error) => Loadable::Error(problem(error, cx)),
                };
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn stop(&mut self, id: String, name: String, confirmed: bool, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        if !self.stopping.insert(id.clone()) {
            return;
        }
        self.failed = None;
        cx.spawn(async move |this, cx| {
            let request = serde_json::to_value(StopRequest {
                id: id.clone(),
                confirmed,
            });
            let reply = engine
                .client()
                .call_as::<Stopped>(methods::STOP_RUNNING, request.unwrap_or_default())
                .await;
            this.update(cx, |page, cx| {
                match reply {
                    // It stays marked until a measurement no longer has it.
                    Ok(Stopped::Stopped | Stopped::Gone) => {}
                    Ok(why) => {
                        page.stopping.remove(&id);
                        page.asked = Some(Asked { id, name, why });
                    }
                    Err(error) => {
                        page.stopping.remove(&id);
                        page.failed = Some(problem(error, cx));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn confirmed(&mut self, cx: &mut Context<Self>) {
        if let Some(asked) = self.asked.take() {
            self.stop(asked.id, asked.name, true, cx);
        }
    }

    fn render_dialog(
        &self,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let asked = self.asked.as_ref()?;
        let theme = Theme::of(cx).for_popup();
        let title = tr(cx, |l| text::confirm(l, asked.name.as_str()));
        let body = match asked.why {
            Stopped::EndsProgram => tr(cx, text::confirm_program),
            _ => tr(cx, text::confirm_run),
        };
        let card = popover::dialog_card(&theme)
            .id("diagnostics-confirm-card")
            .role(gpui::Role::Dialog)
            .aria_label(title.clone())
            .child(popover::dialog_title(&theme, &title))
            .child(div().mt(px(6.0)).child(popover::dialog_body(&theme, body)))
            .child(
                popover::dialog_footer(&theme)
                    .child(
                        popover::btn_ghost(
                            &theme,
                            &tr(cx, msg::settings::organizations_cancel),
                            "diagnostics-cancel",
                        )
                        .id("diagnostics-cancel")
                        .role(gpui::Role::Button)
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.dismiss_on_escape(cx);
                        })),
                    )
                    .child(
                        popover::btn_danger(&theme, &tr(cx, text::stop))
                            .id("diagnostics-confirm")
                            .role(gpui::Role::Button)
                            .on_click(cx.listener(|page, _, _, cx| page.confirmed(cx))),
                    ),
            )
            .into_any_element();
        Some(popover::modal("diagnostics-dialog", viewport, card))
    }

    fn render_total(&self, theme: &Theme, running: &Running, cx: &App) -> gpui::Div {
        let cpu: f32 = running.items.iter().map(|item| item.cpu).sum();
        let memory: u64 = running.items.iter().map(|item| item.memory_bytes).sum();
        let half = |title: String, value: String, whole: String, chart: Chart| {
            let small = |copy: String| {
                div()
                    .text_size(crate::typography::ui_rems(widgets::ROW_DESCRIPTION_SIZE))
                    .line_height(crate::typography::ui_rems(16.0))
                    .text_color(theme.text_muted)
                    .child(copy)
            };
            div()
                .flex_1()
                .min_w_0()
                .child(small(title))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_end()
                        .gap_x(px(6.0))
                        .child(
                            div()
                                .text_size(crate::typography::ui_rems(28.0))
                                .line_height(crate::typography::ui_rems(36.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .font_features(crate::typography::tabular())
                                .text_color(theme.text_strong)
                                .child(value),
                        )
                        // Lifts it to the baseline of the large figure.
                        .child(small(whole).pb(crate::typography::ui_rems(3.5))),
                )
                .child(draw(theme, chart).mt(px(12.0)).w_full().h(px(72.0)))
        };
        widgets::section_card(theme).mt_0().child(
            div()
                .flex()
                .gap(px(32.0))
                .p(px(16.0))
                .child(half(
                    tr(cx, text::cpu),
                    share(cpu, running.processors),
                    tr(cx, |l| text::of_cores(l, running.processors)),
                    self.charts.total_cpu(),
                ))
                .child(half(
                    tr(cx, text::memory),
                    size(memory),
                    tr(cx, |l| text::of_memory(l, size(running.memory_total_bytes))),
                    self.charts.total_memory(),
                )),
        )
    }

    /// The mark of what runs, in the colour it has in the charts.
    fn render_mark(theme: &Theme, item: &Item, owner: Owner) -> AnyElement {
        let icon = match owner {
            Owner::Agent(agent) => crate::pickers::harness_brand_icon(agent).0,
            Owner::Zuse => icons::ZUSE_LOGO,
            Owner::Other => kind_icon(item.kind),
        };
        icons::brand_icon(icon, 16.0, owner.color(theme))
    }

    fn render_stop(
        &self,
        theme: &Theme,
        index: usize,
        item: &Item,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (id, name) = (item.id.clone(), item.name.clone());
        let stopping = self.stopping.contains(&item.id);
        let label = tr(cx, if stopping { text::stopping } else { text::stop });
        widgets::text_action(theme, ActionTone::Quiet, label.clone())
            .id(("diagnostics-stop", index))
            .tab_index(0)
            .role(gpui::Role::Button)
            .aria_label(format!("{label}: {name}"))
            .focus_visible(|s| s.border_2().border_color(theme.accent))
            .when(stopping, |el| el.opacity(0.5))
            .on_click(cx.listener(move |page, _, _, cx| {
                page.stop(id.clone(), name.clone(), false, cx);
            }))
    }

    /// An agent or a terminal is a row; what it runs are short lines under it.
    fn render_item(
        &self,
        theme: &Theme,
        index: usize,
        running: &Running,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item = &running.items[index];
        let nested = item.parent.is_some();
        let owner = Owner::of(item, &running.items);
        let chat = item.chat.as_ref().map(|chat| chat_title(chat, cx));
        let mut meta = Vec::new();
        // An agent's mark and name say what it is.
        if item.kind != Kind::Agent || chat.is_none() {
            meta.push(kind_label(item.kind, cx));
        }
        meta.extend(item.port.map(|port| format!("localhost:{port}")));
        // A nested row is under the one that names the chat.
        meta.extend(chat.filter(|_| !nested));
        let meta = widgets::meta_line(
            theme,
            meta.into_iter()
                .map(|part| {
                    let part = SensitiveText::new(part);
                    div().truncate().child(part).into_any_element()
                })
                .collect(),
        );
        let title = div()
            .truncate()
            .child(widgets::row_title(theme, item.name.clone()));
        let used = |id: &'static str, value: String, peak: String, chart: Chart| {
            div()
                .id((id, index))
                .flex_none()
                .w(px(116.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .tip(tr(cx, |l| text::peak(l, peak.as_str())))
                .child(draw(theme, chart).w(px(52.0)).h(px(20.0)))
                .child(
                    div()
                        .flex_1()
                        .text_right()
                        .text_size(crate::typography::ui_rems(widgets::ROW_DESCRIPTION_SIZE))
                        .font_features(crate::typography::tabular())
                        .text_color(if nested { theme.text_muted } else { theme.text })
                        .child(value),
                )
        };
        let (cpu, memory) = (self.charts.cpu(&item.id), self.charts.memory(&item.id));
        let cpu = used(
            "diagnostics-cpu",
            share(item.cpu, running.processors),
            share(cpu.peak, running.processors),
            cpu,
        );
        let memory = used(
            "diagnostics-memory",
            size(item.memory_bytes),
            size(memory.peak as u64),
            memory,
        );
        let last_nested = nested
            && running
                .items
                .get(index + 1)
                .is_none_or(|next| next.parent.is_none());
        widgets::card_row(theme, index == 0 || nested)
            .flex_nowrap()
            .when(nested, |row| {
                row.pl(px(38.0))
                    .py_0()
                    .min_h(px(32.0))
                    .when(last_nested, |row| row.mb(px(8.0)))
            })
            .when(!nested, |row| {
                row.child(
                    div()
                        .flex_none()
                        .child(Self::render_mark(theme, item, owner)),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(nested, |copy| copy.flex().items_center().gap(px(8.0)))
                    .child(title)
                    .child(meta.when(nested, |meta| meta.mt_0())),
            )
            .child(cpu)
            .child(memory.ml(px(12.0)))
            // Zuse's own row keeps the others' columns in line.
            .child(
                div()
                    .flex_none()
                    .w(px(76.0))
                    .flex()
                    .justify_end()
                    .when(item.can_stop(), |place| {
                        place.child(self.render_stop(theme, index, item, cx))
                    }),
            )
            .into_any_element()
    }

    fn render_running(
        &self,
        theme: &Theme,
        running: &Running,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut card = widgets::section_card(theme).mt_0();
        for index in 0..running.items.len() {
            card = card.child(self.render_item(theme, index, running, cx));
        }
        if running.items.len() < 2 {
            card = card.child(note(theme, running.items.is_empty(), tr(cx, text::idle)));
        }
        widgets::group(theme, tr(cx, text::running), tr(cx, text::running_detail)).child(card)
    }

    fn render_errors(&self, theme: &Theme, cx: &App) -> gpui::Div {
        let mut card = widgets::section_card(theme).mt_0();
        for (index, error) in self.errors.iter().enumerate() {
            let time = error.at.with_timezone(&chrono::Local).format("%H:%M");
            card = card.child(
                widgets::card_row(theme, index == 0).child(widgets::row_copy(
                    theme,
                    &error.message,
                    &format!("{} · {time}", chat_title(&error.chat, cx)),
                )),
            );
        }
        if self.errors.is_empty() {
            card = card.child(note(theme, true, tr(cx, text::errors_none)));
        }
        widgets::group(theme, tr(cx, text::errors), tr(cx, text::errors_detail)).child(card)
    }

    fn render_checks(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut card = widgets::section_card(theme).mt_0();
        let mut copy = None;
        match &self.checks {
            Loadable::Ready(report) => {
                let fine = report.count(Status::Fine);
                let shown = report
                    .checks
                    .iter()
                    .filter(|check| self.all_checks || check.status != Status::Fine);
                let mut rows = 0;
                for check in shown {
                    card = card.child(check_row(theme, rows == 0, check));
                    rows += 1;
                }
                if !self.all_checks && fine > 0 {
                    let label = tr(cx, |l| text::checks_fine(l, fine));
                    card = card.child(
                        widgets::card_row(theme, rows == 0)
                            .id("diagnostics-all-checks")
                            .cursor_pointer()
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .aria_label(label.clone())
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.all_checks = true;
                                cx.notify();
                            }))
                            .child(status_icon(theme, Status::Fine))
                            .child(widgets::row_copy(theme, &label, ""))
                            .child(
                                icons::icon(icons::ALT_ARROW_DOWN)
                                    .size(px(12.0))
                                    .flex_none()
                                    .text_color(theme.text_muted),
                            ),
                    );
                }
                let report = plain(report);
                copy = Some(
                    widgets::text_action(theme, ActionTone::Quiet, tr(cx, text::copy))
                        .id("diagnostics-copy")
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(report.clone()));
                            let copied = tr(cx, text::copied);
                            crate::toast::success(cx, copied);
                        })),
                );
            }
            Loadable::Error(error) => {
                card = card.child(
                    widgets::card_row(theme, true)
                        .child(widgets::inline_error(theme, error.clone())),
                );
            }
            Loadable::Idle | Loadable::Loading => {
                card = card.child(note(theme, true, tr(cx, text::checking)));
            }
        }
        let checking = self.checking.is_some();
        let again = tr(
            cx,
            if checking {
                text::checking
            } else {
                text::check_again
            },
        );
        let again = widgets::text_action(theme, ActionTone::Filled, again)
            .id("diagnostics-check")
            .tab_index(0)
            .role(gpui::Role::Button)
            .when(checking, |el| el.opacity(0.5))
            .on_click(cx.listener(|page, _, _, cx| {
                if page.checking.is_none() {
                    page.check(cx);
                }
            }));
        let actions = div().flex().gap(px(6.0)).children(copy).child(again);
        widgets::group_with_action(
            theme,
            tr(cx, text::checks),
            tr(cx, text::checks_detail),
            Some(actions.into_any_element()),
        )
        .child(card)
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }
}

/// A row that says there is nothing, or not yet.
fn note(theme: &Theme, first: bool, copy: String) -> gpui::Div {
    widgets::card_row(theme, first).child(
        div()
            .text_size(crate::typography::ui_rems(widgets::ROW_DESCRIPTION_SIZE))
            .text_color(theme.text_muted)
            .child(SensitiveText::new(copy)),
    )
}

fn status_icon(theme: &Theme, status: Status) -> gpui::Svg {
    let (icon, color) = match status {
        Status::Fine => (icons::CHECK_CIRCLE, theme.success),
        Status::Warning => (icons::DANGER_TRIANGLE, theme.warning),
        Status::Problem => (icons::CLOSE_CIRCLE, theme.danger),
    };
    icons::icon(icon)
        .size(px(14.0))
        .flex_none()
        .text_color(color)
}

fn check_row(theme: &Theme, first: bool, check: &Check) -> gpui::Div {
    let copy = widgets::row_copy(theme, &check.title, &check.detail);
    widgets::card_row(theme, first)
        .child(status_icon(theme, check.status))
        .child(copy.children(check.fix.as_ref().map(|fix| {
            div()
                .text_size(crate::typography::ui_rems(widgets::ROW_DESCRIPTION_SIZE))
                .line_height(crate::typography::ui_rems(16.))
                .text_color(theme.text)
                .child(SensitiveText::new(fix.replace('`', "")))
        })))
}

impl popover::ScrollRailHost for DiagnosticsPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

impl Render for DiagnosticsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.seen = true;
        self.watch(cx);
        let theme = Theme::of(cx).for_settings_surface();
        let mut stack = widgets::section_stack();
        if let Some(error) = &self.failed {
            stack = stack.child(widgets::inline_error(&theme, error.clone()));
        }
        // Moved out while it draws, so nothing is copied on every frame.
        let running = std::mem::replace(&mut self.running, Loadable::Loading);
        stack = match &running {
            Loadable::Ready(running) => stack
                .child(self.render_total(&theme, running, cx))
                .child(self.render_running(&theme, running, cx))
                .child(self.render_errors(&theme, cx)),
            Loadable::Error(error) => stack.child(widgets::inline_error(&theme, error.clone())),
            Loadable::Idle | Loadable::Loading => stack.child(
                div()
                    .text_size(crate::typography::ui_rems(widgets::ROW_DESCRIPTION_SIZE))
                    .text_color(theme.text_muted)
                    .child(tr(cx, text::measuring)),
            ),
        };
        self.running = running;
        let stack = stack
            .child(self.render_checks(&theme, cx))
            .child(self.collector.clone());
        let dialog = self.render_dialog(window.viewport_size(), cx);
        let scrollbar = popover::rail(self, "diagnostics-page-scrollbar", &theme, cx);
        div()
            .id("diagnostics-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("diagnostics-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(
                            widgets::settings_page_column(window)
                                .child(widgets::section_title(
                                    &theme,
                                    &tr(cx, text::title),
                                    &tr(cx, text::description),
                                ))
                                .child(stack),
                        ),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
            .children(dialog)
    }
}

#[cfg(test)]
mod tests;
