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
use chart::{Chart, Charts, Owner, Plot, Use};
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
    cpu: Plot,
    memory: Plot,
    /// The row under the pointer. The charts show it alone.
    pointed: Option<String>,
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
            cpu: Plot::default(),
            memory: Plot::default(),
            pointed: None,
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
        cx.on_release(|page, cx| {
            page.cpu.release(cx);
            page.memory.release(cx);
        })
        .detach();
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

    /// What is used now over how it was, of everything or of the row under the
    /// pointer. Before the first measurement it has the same size.
    fn render_total(&self, theme: &Theme, running: Option<&Running>, cx: &App) -> gpui::Div {
        let pointed = running.and_then(|running| {
            let id = self.pointed.as_ref()?;
            running.items.iter().find(|item| item.id == *id)
        });
        let half = |title: String, figures: Option<(String, String)>, plot: &Plot, chart: Chart| {
            let title = match pointed {
                Some(item) => format!("{title} · {}", item.name),
                None => title,
            };
            let color = if figures.is_some() {
                theme.text_strong
            } else {
                theme.text_faint
            };
            let (value, whole) = figures.unwrap_or_else(|| ("–".into(), tr(cx, text::measuring)));
            div()
                .flex_1()
                .min_w_0()
                .child(small(theme, title).truncate())
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_none()
                                .text_size(crate::typography::ui_rems(32.0))
                                .line_height(crate::typography::ui_rems(44.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .font_features(crate::typography::tabular())
                                .text_color(color)
                                .child(value),
                        )
                        // Lifts it to the baseline of the large figure.
                        .child(
                            small(theme, whole)
                                .min_w_0()
                                .truncate()
                                .pb(crate::typography::ui_rems(7.0)),
                        ),
                )
                .child(plot.draw(theme, chart).mt(px(8.0)).w_full().h(px(96.0)))
        };
        let figures = running.map(|running| {
            let tops = running.items.iter().filter(|item| item.parent.is_none());
            let used: Vec<_> = match pointed {
                Some(item) => vec![Use::of(item, &running.items)],
                None => tops.map(|item| Use::of(item, &running.items)).collect(),
            };
            let cpu = used.iter().map(|used| used.cpu).sum();
            let memory: f32 = used.iter().map(|used| used.memory).sum();
            let total = size(running.memory_total_bytes);
            (
                (
                    share(cpu, running.processors),
                    tr(cx, |l| text::of_cores(l, running.processors)),
                ),
                (size(memory as u64), tr(cx, |l| text::of_memory(l, total))),
            )
        });
        let (cpu, memory) = figures.unzip();
        let (cpu_chart, memory_chart) = match pointed {
            Some(item) => (self.charts.cpu(&item.id), self.charts.memory(&item.id)),
            None => (self.charts.total_cpu(), self.charts.total_memory()),
        };
        div()
            .flex()
            .gap(px(40.0))
            .child(half(tr(cx, text::cpu), cpu, &self.cpu, cpu_chart))
            .child(half(
                tr(cx, text::memory),
                memory,
                &self.memory,
                memory_chart,
            ))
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
        let (quiet, wash, danger) = (theme.text_muted, theme.glass_hover(), theme.danger);
        div()
            .id(("diagnostics-stop", index))
            .size(px(24.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .cursor_pointer()
            .group("diagnostics-stop")
            .hover(move |s| s.bg(wash))
            .tab_index(0)
            .role(gpui::Role::Button)
            .aria_label(format!("{label}: {name}"))
            .focus_visible(|s| s.border_2().border_color(theme.accent))
            .when(stopping, |el| el.opacity(0.4))
            .tip(label)
            .on_click(cx.listener(move |page, _, _, cx| {
                page.stop(id.clone(), name.clone(), false, cx);
            }))
            .child(
                icons::icon(icons::STOP)
                    .size(px(10.0))
                    .text_color(quiet)
                    .group_hover("diagnostics-stop", move |s| s.text_color(danger)),
            )
    }

    /// An agent or a terminal, or a shorter line for what it runs.
    fn render_item(
        &self,
        theme: &Theme,
        index: usize,
        running: &Running,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item = &running.items[index];
        let nested = item.parent.is_some();
        let chat = item.chat.as_ref().map(|chat| chat_title(chat, cx));
        let detail = match (item.kind, item.port, chat) {
            (_, Some(port), _) => format!("localhost:{port}"),
            // A nested row is under the one that names the chat.
            (_, _, Some(chat)) if !nested => chat,
            (kind, ..) => kind_label(kind, cx),
        };
        let used = Use::of(item, &running.items);
        let figure = |value: String| {
            small(theme, value)
                .flex_none()
                .w(px(FIGURE_WIDTH))
                .text_right()
                .font_features(crate::typography::tabular())
                .when(!nested, |el| el.text_color(theme.text))
        };
        let id = item.id.clone();
        div()
            .id(("diagnostics-item", index))
            .flex()
            .items_center()
            .gap(px(12.0))
            .mx(px(-12.0))
            .px(px(12.0))
            .rounded(px(8.0))
            .h(crate::typography::ui_rems(if nested { 30.0 } else { 36.0 }))
            .when(index > 0 && !nested, |row| row.mt(px(8.0)))
            .hover(|row| row.bg(theme.glass_hover()))
            .on_hover(cx.listener(move |page, hovered: &bool, _, cx| {
                if *hovered {
                    page.pointed = Some(id.clone());
                } else if page.pointed.as_ref() == Some(&id) {
                    page.pointed = None;
                }
                cx.notify();
            }))
            .child(div().flex_none().w(px(16.0)).when(!nested, |place| {
                let owner = Owner::of(item, &running.items);
                place.child(Self::render_mark(theme, item, owner))
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap(px(8.0))
                    .child(if nested {
                        small(theme, item.name.clone()).text_color(theme.text)
                    } else {
                        widgets::row_title(theme, item.name.clone())
                    })
                    .child(small(theme, detail).flex_1().min_w_0().truncate()),
            )
            .child(figure(share(used.cpu, running.processors)))
            .child(figure(size(used.memory as u64)))
            // Zuse's own row keeps the others' columns in line.
            .child(
                div()
                    .flex_none()
                    .w(px(24.0))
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
        let column = |name: String| {
            small(theme, name)
                .flex_none()
                .w(px(FIGURE_WIDTH))
                .text_right()
        };
        let columns = div()
            .flex()
            .gap(px(12.0))
            .pr(px(36.0))
            .child(column(tr(cx, text::cpu)))
            .child(column(tr(cx, text::memory)));
        let mut section = section(theme, tr(cx, text::running), Some(columns));
        for index in 0..running.items.len() {
            section = section.child(self.render_item(theme, index, running, cx));
        }
        section.when(running.items.len() < 2, |section| {
            section.child(small(theme, tr(cx, text::idle)).mt(px(8.0)))
        })
    }

    fn render_errors(&self, theme: &Theme, cx: &App) -> gpui::Div {
        let rows = self.errors.iter().map(|error| {
            let time = error.at.with_timezone(&chrono::Local).format("%H:%M");
            let chat = chat_title(&error.chat, cx);
            line().child(widgets::row_copy(
                theme,
                &error.message,
                &format!("{chat} · {time}"),
            ))
        });
        section(theme, tr(cx, text::errors), None).children(rows)
    }

    fn render_checks(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut rows = Vec::new();
        let mut copy = None;
        match &self.checks {
            Loadable::Ready(report) => {
                let fine = report.count(Status::Fine);
                let shown = report
                    .checks
                    .iter()
                    .filter(|check| self.all_checks || check.status != Status::Fine);
                rows.extend(shown.map(|check| check_row(theme, check).into_any_element()));
                if !self.all_checks && fine > 0 {
                    let label = tr(cx, |l| text::checks_fine(l, fine));
                    rows.push(
                        line()
                            .id("diagnostics-all-checks")
                            .cursor_pointer()
                            .rounded(px(6.0))
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .aria_label(label.clone())
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.all_checks = true;
                                cx.notify();
                            }))
                            .child(status_icon(theme, Status::Fine))
                            .child(widgets::row_title(theme, label))
                            .child(
                                icons::icon(icons::ALT_ARROW_DOWN)
                                    .size(px(12.0))
                                    .flex_none()
                                    .text_color(theme.text_muted),
                            )
                            .into_any_element(),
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
                rows.push(widgets::inline_error(theme, error.clone()).into_any_element());
            }
            // The button says that it checks.
            Loadable::Idle | Loadable::Loading => {}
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
        let again = widgets::text_action(theme, ActionTone::Quiet, again)
            .id("diagnostics-check")
            .tab_index(0)
            .role(gpui::Role::Button)
            .when(checking, |el| el.opacity(0.5))
            .on_click(cx.listener(|page, _, _, cx| {
                if page.checking.is_none() {
                    page.check(cx);
                }
            }));
        // The words, not the buttons' edges, end where the page does.
        let actions = div().flex().mr(px(-16.0)).children(copy).child(again);
        section(theme, tr(cx, text::checks), Some(actions)).children(rows)
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }
}

/// The width of a column of numbers.
const FIGURE_WIDTH: f32 = 72.0;

fn small(theme: &Theme, copy: String) -> gpui::Div {
    div()
        .text_size(crate::typography::ui_rems(widgets::ROW_DESCRIPTION_SIZE))
        .line_height(crate::typography::ui_rems(16.0))
        .text_color(theme.text_muted)
        .child(SensitiveText::new(copy))
}

/// A part of the page: a title, with something at its right, over rows without
/// frames or lines.
fn section(theme: &Theme, title: String, end: Option<gpui::Div>) -> gpui::Div {
    div().flex().flex_col().child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .min_h(px(28.0))
            .mb(px(8.0))
            .child(
                div()
                    .text_size(crate::typography::ui_rems(15.0))
                    .line_height(crate::typography::ui_rems(20.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_strong)
                    .child(title),
            )
            .children(end),
    )
}

/// A row of a [`section`].
fn line() -> gpui::Div {
    div().flex().items_center().gap(px(12.0)).py(px(6.0))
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

fn check_row(theme: &Theme, check: &Check) -> gpui::Div {
    let fix = check.fix.as_ref().map(|fix| fix.replace('`', ""));
    line()
        .items_start()
        .child(status_icon(theme, check.status).mt(px(2.0)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(widgets::row_title(theme, check.title.clone()))
                .child(small(theme, check.detail.clone()))
                .children(fix.map(|fix| small(theme, fix).text_color(theme.text))),
        )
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
        let mut stack = div().mt(px(24.0)).flex().flex_col().gap(px(40.0));
        if let Some(error) = &self.failed {
            stack = stack.child(widgets::inline_error(&theme, error.clone()));
        }
        // Moved out while it draws, so nothing is copied on every frame.
        let running = std::mem::replace(&mut self.running, Loadable::Loading);
        stack = match &running {
            Loadable::Ready(running) => stack
                .child(self.render_total(&theme, Some(running), cx))
                .child(self.render_running(&theme, running, cx))
                .when(!self.errors.is_empty(), |stack| {
                    stack.child(self.render_errors(&theme, cx))
                }),
            Loadable::Error(error) => stack.child(widgets::inline_error(&theme, error.clone())),
            Loadable::Idle | Loadable::Loading => stack.child(self.render_total(&theme, None, cx)),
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
