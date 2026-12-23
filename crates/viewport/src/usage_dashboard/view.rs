pub(super) use super::format::{money, tokens};
use super::*;
use crate::localization::message as tr;
use crate::{
    assets::icon,
    palette::{self, rgb},
    settings_style as style,
    shell::{BG, BORDER, MUTED, TEXT},
};
use zuse_i18n::messages as msg;
use zuse_protocol::{
    HarnessId,
    usage::{CostStatus, Group},
};

pub(super) fn row() -> Div {
    div().flex().items_center()
}
pub(super) fn column() -> Div {
    div().flex().flex_col()
}
pub(super) fn label(text: impl Into<SharedString>, size: f32) -> Div {
    div()
        .text_size(px(size))
        .line_height(px(size * 1.35))
        .child(text.into())
}
fn frame() -> Div {
    column()
        .flex_none()
        .rounded(px(12.))
        .p(px(4.))
        .bg(style::frame_bg())
}
fn card() -> Div {
    column()
        .rounded(px(10.))
        .border_1()
        .border_color(palette::tone(
            gpui::rgb(0xffffff).opacity(0.08).into(),
            gpui::rgb(0xe1e7df).into(),
        ))
        .bg(style::card_bg())
        .min_w_0()
}
/// A 6px dithered meter (2px cells) filled to `fraction` in `on`, over a dotted track.
fn dither_meter(fraction: f32, on: Hsla) -> Div {
    div()
        .relative()
        .flex_none()
        .w_full()
        .h(px(6.))
        .child(crate::dither::meter(
            fraction.clamp(0., 1.),
            on,
            rgb(MUTED).opacity(0.3).into(),
        ))
}
/// The ranked share colour, or muted ink past the palette.
fn share_color(index: usize) -> Hsla {
    crate::dither::SHARE_COLORS
        .get(index)
        .map_or_else(|| rgb(MUTED).into(), |color| rgb(*color).into())
}
fn cloud_money(value: Option<f64>) -> String {
    match value {
        Some(value) if value > 0. && value < 0.01 => "<$0.01".into(),
        Some(value) => money(Some(value)),
        None => "—".into(),
    }
}
fn delta(value: Option<f64>, previous: Option<f64>) -> Option<String> {
    let (v, p) = (value?, previous?);
    if p == 0. {
        return None;
    }
    let d = ((v - p) / p * 100. + 0.5).floor();
    Some(format!("{}{d:.0}% vs prior", if d > 0. { "+" } else { "" }))
}
fn date(group: &Group) -> String {
    group
        .ended_at
        .or(group.started_at)
        .map(|d| {
            d.with_timezone(&Local)
                .format("Last active %-m/%-d/%Y")
                .to_string()
        })
        .unwrap_or_else(|| "Last active unavailable".into())
}
pub(super) const PROVIDERS: [(HarnessId, &str, &str, &str); 5] = [
    (
        HarnessId::ClaudeCode,
        "claude",
        "Claude Code",
        "claude-mark",
    ),
    (HarnessId::Codex, "codex", "Codex", "openai-mark"),
    (HarnessId::Grok, "grok", "Grok", "grok-mark"),
    (HarnessId::Gemini, "gemini", "Gemini", "gemini-mark"),
    (HarnessId::Kiro, "kiro", "Kiro", "kiro-mark"),
];
impl UsageDashboard {
    fn button(
        &mut self,
        id: impl Into<String>,
        text: impl Into<SharedString>,
        selected: bool,
        action: Action,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = id.into();
        let enabled = match &action {
            Action::Scope(true) => self.properties.project.is_some(),
            Action::Page(offset) => *offset != self.offset && !self.pending(Kind::Sessions),
            Action::Refresh => !self.pending(Kind::Report),
            _ => true,
        };
        let focus = self
            .focus
            .entry(id.clone())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone();
        let key = action.clone();
        row()
            .id(SharedString::from(id))
            .role(Role::Button)
            .aria_label(text.into())
            .track_focus(&focus)
            .tab_index(if enabled { 0 } else { -1 })
            .flex_none()
            .h(px(24.))
            .px(px(8.))
            .justify_center()
            .rounded(px(5.))
            .text_size(px(10.))
            .line_height(px(13.5))
            .text_color(rgb(if selected { TEXT } else { MUTED }))
            .when(selected, |v| v.bg(rgb(BG)))
            .when(enabled, |v| v.hover(|v| v.bg(style::frame_bg())))
            .focus_visible(|v| v.border_1().border_color(rgb(TEXT).opacity(0.3)))
            .when(enabled, |v| v.cursor_pointer())
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                if enabled {
                    window.focus(&focus, cx);
                }
                cx.stop_propagation();
            })
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                if enabled && matches!(e.keystroke.key.as_str(), "enter" | "space") {
                    this.action(key.clone(), window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                if enabled {
                    this.action(action.clone(), window, cx);
                }
            }))
    }
    pub(super) fn text_button(
        &mut self,
        id: impl Into<String>,
        text: &str,
        selected: bool,
        action: Action,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.button(id, text.to_owned(), selected, action, cx)
            .child(text.to_owned())
    }
    fn cloud_usage_body(&mut self, wide: bool, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut body = column().w_full().gap(px(16.)).p(px(24.));
        let Some(report) = self.cloud_report.clone() else {
            let message = self.report_error.clone();
            return body.child(match message {
                Some(error) => label(error, 12.).text_color(rgb(MUTED)).into_any_element(),
                None => self.skeleton(wide),
            });
        };
        // Breadcrumb for drill-downs into a machine, chat or Intern.
        let crumbs: Vec<String> = [
            self.cloud_intern.as_ref().and_then(|id| {
                self.properties
                    .interns
                    .iter()
                    .find(|intern| &intern.id == id)
                    .map(|intern| intern.label.clone())
            }),
            self.cloud_machine.as_ref().map(|id| {
                self.cloud_names
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| id.clone())
            }),
            self.cloud_chat.as_ref().map(|id| {
                self.cloud_names
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| "Chat".into())
            }),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !crumbs.is_empty() {
            let mut trail = row().gap(px(2.)).child(
                self.text_button(
                    "usage-cloud-back",
                    "All cloud machines",
                    false,
                    Action::CloudMachine(None),
                    cx,
                )
                .text_size(px(12.)),
            );
            let count = crumbs.len();
            for (index, crumb) in crumbs.into_iter().enumerate() {
                trail = trail
                    .child(label("/", 12.).text_color(rgb(MUTED)).px(px(2.)))
                    .child(
                        label(crumb, 12.)
                            .px(px(6.))
                            .max_w(px(320.))
                            .truncate()
                            .text_color(rgb(if index + 1 == count { TEXT } else { MUTED })),
                    );
            }
            body = body.child(trail);
        }

        let summary = report.summary.clone();
        let chart = Overview {
            bucket: "day".into(),
            generated_at: report.generated_at,
            summary: summary.clone(),
            session_count: report.by_chat.len(),
            previous_summary: None,
            previous_session_count: None,
            groups: report.by_day.clone(),
            by_source: report.by_model.clone(),
            by_model: report.by_model.clone(),
            by_project: Vec::new(),
            previous_by_source: Vec::new(),
            previous_by_model: Vec::new(),
            previous_by_project: Vec::new(),
            sources: Vec::new(),
        };
        body = body.child(self.usage_chart(&chart, wide, window, cx));

        // Headline figures.
        let funding = report
            .by_funding
            .iter()
            .map(|group| format!("{} {}", group.label, money(group.summary.cost_usd)))
            .collect::<Vec<_>>()
            .join(" · ");
        let figures = [
            (
                "Model cost",
                cloud_money(summary.cost_usd),
                if report.partial || summary.cost_status == CostStatus::Partial {
                    "Partial estimate".to_owned()
                } else if funding.is_empty() {
                    "At published model rates".to_owned()
                } else {
                    funding
                },
            ),
            (
                "Tokens",
                tokens(summary.tokens.total()),
                format!(
                    "{} in · {} out",
                    tokens(summary.tokens.input_tokens),
                    tokens(summary.tokens.output_tokens)
                ),
            ),
            (
                "Chats",
                report.by_chat.len().to_string(),
                format!(
                    "{} {}",
                    report.by_machine.len(),
                    if report.by_machine.len() == 1 {
                        "machine"
                    } else {
                        "machines"
                    }
                ),
            ),
            (
                "Machine time",
                report
                    .compute
                    .as_ref()
                    .map(|compute| format!("{} min", compute.minutes))
                    .unwrap_or_else(|| "—".into()),
                report
                    .compute
                    .as_ref()
                    .map(|compute| {
                        let day = |value| {
                            chrono::DateTime::from_timestamp_millis(value)
                                .map(|time| time.format("%b %-d").to_string())
                                .unwrap_or_default()
                        };
                        format!(
                            "{} – {}",
                            day(compute.period_start),
                            day(compute.period_end)
                        )
                    })
                    .unwrap_or_else(|| "This billing period".into()),
            ),
        ];
        let mut cards = div().grid().grid_cols(if wide { 4 } else { 2 }).gap(px(4.));
        for (name, value, hint) in figures {
            cards = cards.child(
                card()
                    .min_h(px(88.))
                    .p(px(16.))
                    .child(
                        label(name, 11.)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(MUTED)),
                    )
                    .child(
                        label(value, 20.)
                            .line_height(px(28.))
                            .font_weight(FontWeight::MEDIUM)
                            .font_features(table::tabular())
                            .mt(px(6.))
                            .truncate(),
                    )
                    .child(
                        label(hint, 10.)
                            .text_color(rgb(MUTED))
                            .mt(px(6.))
                            .truncate(),
                    ),
            );
        }
        body = body.child(frame().child(cards));
        if self.cloud_machine.is_none() && self.cloud_chat.is_none() && self.cloud_intern.is_none()
        {
            body = body.children(self.budgets(cx));
        }

        if let Some(team) = &report.team_minutes {
            use crate::cloud_settings::kit;
            let mut members = div().flex().flex_col();
            if team.is_empty() {
                members = members.child(kit::row_item(true, None, "No member usage yet", "", None));
            }
            for (index, member) in team.iter().enumerate() {
                let minutes = &member.minutes;
                let used = zuse_model::cloud_billing::grouped(minutes.used_machine_minutes);
                let amount = minutes.limit_machine_minutes.map_or_else(
                    || format!("{used} min"),
                    |limit| format!("{used} / {} min", zuse_model::cloud_billing::grouped(limit)),
                );
                members = members.child(kit::row_item(
                    index == 0,
                    None,
                    member.name.clone(),
                    "",
                    Some(label(amount, 12.).into_any_element()),
                ));
            }
            body = body.child(kit::section(
                "Team",
                "Settled machine minutes this billing period",
                None,
                members,
            ));
        }

        // Breakdown: a quiet word switch over a table with dithered share meters.
        let names = ["Chats", "Machines", "Models", "Interns"];
        let mut switch = row().gap(px(2.));
        for (index, name) in names.into_iter().enumerate() {
            if index == 3 && (self.cloud_intern.is_some() || self.properties.interns.is_empty()) {
                continue;
            }
            let selected = index == self.cloud_breakdown;
            if index > 0 {
                switch = switch.child(div().w(px(1.)).h(px(9.)).bg(rgb(BORDER)));
            }
            switch = switch.child(
                self.text_button(
                    format!("usage-cloud-tab-{index}"),
                    name,
                    false,
                    Action::CloudBreakdown(index),
                    cx,
                )
                .text_size(px(11.))
                .text_color(rgb(if selected { TEXT } else { MUTED })),
            );
        }
        let mut groups = match self.cloud_breakdown {
            1 => report.by_machine.clone(),
            2 => report.by_model.clone(),
            3 => self
                .properties
                .interns
                .iter()
                .filter_map(|intern| {
                    let mut summary = zuse_protocol::usage::Summary::default();
                    for group in &report.by_chat {
                        if intern.conversations.contains(&group.key) {
                            summary.add(&group.summary);
                        }
                    }
                    (summary.record_count > 0).then(|| Group {
                        key: intern.id.clone(),
                        label: intern.label.clone(),
                        summary,
                        started_at: None,
                        ended_at: None,
                        source_ids: Vec::new(),
                    })
                })
                .collect(),
            _ => report.by_chat.clone(),
        };
        groups.sort_by(|a, b| {
            b.summary
                .cost_usd
                .unwrap_or(0.)
                .total_cmp(&a.summary.cost_usd.unwrap_or(0.))
                .then(b.summary.tokens.total().cmp(&a.summary.tokens.total()))
        });
        let total_cost = groups
            .iter()
            .map(|group| group.summary.cost_usd.unwrap_or(0.))
            .sum::<f64>();
        let total_tokens = groups
            .iter()
            .map(|group| group.summary.tokens.total() as f64)
            .sum::<f64>()
            .max(1.);
        let cell = |text: String, width: f32| {
            label(text, 12.)
                .w(px(width))
                .flex_none()
                .text_align(TextAlign::Right)
                .font_features(table::tabular())
        };
        let mut table = column().w_full().child(
            row()
                .h(px(32.))
                .px(px(14.))
                .gap(px(12.))
                .border_b_1()
                .border_color(rgb(BORDER))
                .text_color(rgb(MUTED))
                .child(
                    label(
                        ["Chat", "Machine", "Model", "Intern"][self.cloud_breakdown.min(3)],
                        12.,
                    )
                    .flex_1()
                    .font_weight(FontWeight::MEDIUM),
                )
                .child(cell("Share".into(), 148.).font_weight(FontWeight::MEDIUM))
                .child(cell("Tokens".into(), 72.).font_weight(FontWeight::MEDIUM))
                .child(cell("Spend".into(), 72.).font_weight(FontWeight::MEDIUM)),
        );
        if groups.is_empty() {
            table = table.child(
                row()
                    .h(px(64.))
                    .justify_center()
                    .child(label("No cloud usage in this period", 12.).text_color(rgb(MUTED))),
            );
        }
        let count = groups.len();
        for (index, group) in groups.iter().enumerate() {
            let share = if total_cost > 0. {
                group.summary.cost_usd.unwrap_or(0.) / total_cost
            } else {
                group.summary.tokens.total() as f64 / total_tokens
            };
            let leading = index < 3;
            let action = match self.cloud_breakdown {
                1 => Some(Action::CloudMachine(Some(group.key.clone()))),
                3 => Some(Action::CloudIntern(group.key.clone())),
                0 if self.cloud_chat.is_none() => report
                    .chat_machines
                    .get(&group.key)
                    .map(|machine| Action::CloudChat(machine.clone(), group.key.clone())),
                _ => None,
            };
            let line = row()
                .id(SharedString::from(format!("usage-cloud-row-{index}")))
                .h(px(36.))
                .px(px(14.))
                .gap(px(12.))
                .when(index + 1 < count, |row| {
                    row.border_b_1().border_color(rgb(BORDER))
                })
                .hover(|row| row.bg(rgb(TEXT).opacity(0.03)))
                .child(
                    div()
                        .size(px(6.))
                        .flex_none()
                        .rounded(px(2.))
                        .bg(share_color(index)),
                )
                .child(
                    label(group.label.clone(), 12.)
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(if leading { TEXT } else { MUTED })),
                )
                .child(
                    row()
                        .w(px(148.))
                        .flex_none()
                        .gap(px(12.))
                        .justify_end()
                        .child(dither_meter(share as f32, share_color(index)).w(px(88.)))
                        .child(cell(format::share(share * 100.), 48.).text_color(rgb(MUTED))),
                )
                .child(cell(tokens(group.summary.tokens.total()), 72.).text_color(rgb(MUTED)))
                .child(cell(cloud_money(group.summary.cost_usd), 72.));
            table = table.child(match action {
                Some(action) => line
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.action(action.clone(), window, cx)
                    }))
                    .into_any_element(),
                None => line.into_any_element(),
            });
        }
        body.child(
            frame()
                .child(
                    row()
                        .h(px(44.))
                        .px(px(12.))
                        .justify_between()
                        .child(
                            row()
                                .gap(px(8.))
                                .child(
                                    label(tr(cx, msg::usage::usage_dashboard_breakdown), 14.)
                                        .font_weight(FontWeight::MEDIUM),
                                )
                                .child(label(count.to_string(), 12.).text_color(rgb(MUTED))),
                        )
                        .child(switch),
                )
                .child(card().overflow_hidden().child(table)),
        )
    }
    pub(super) fn view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let wide = window.viewport_size().width >= px(1024.);
        let report = self.report.clone();
        let mut scope = row()
            .p(px(2.))
            .rounded(px(6.))
            .bg(style::frame_bg().opacity(0.55))
            .child(self.text_button(
                "usage-global",
                "All projects",
                !self.project_scope,
                Action::Scope(false),
                cx,
            ));
        let sources = row()
            .p(px(2.))
            .rounded(px(6.))
            .bg(style::frame_bg().opacity(0.55))
            .child(self.text_button(
                "usage-local-source",
                "Local",
                !self.cloud,
                Action::Cloud(false),
                cx,
            ))
            .child(self.text_button(
                "usage-cloud-source",
                "Cloud",
                self.cloud,
                Action::Cloud(true),
                cx,
            ));
        let available = self.properties.project.is_some();
        scope = scope.child(
            self.text_button(
                "usage-current",
                "Current",
                self.project_scope,
                Action::Scope(true),
                cx,
            )
            .when(!available, |v| v.opacity(0.5)),
        );
        let mut periods = row()
            .p(px(2.))
            .rounded(px(6.))
            .bg(style::frame_bg().opacity(0.55));
        for days in [7, 30, 90] {
            let name = format!("{days}D");
            periods = periods.child(self.text_button(
                format!("usage-period-{days}"),
                &name,
                self.period == days,
                Action::Period(days),
                cx,
            ));
        }
        let refreshing = self.pending(Kind::Report);
        let refresh = self
            .button("usage-refresh", "Refresh usage", false, Action::Refresh, cx)
            .size(px(32.))
            .px_0()
            .when(refreshing, |v| v.opacity(0.55))
            .child(icon("refresh").size(px(14.)));
        let controls = row()
            .flex_none()
            .w_full()
            .flex_wrap()
            .justify_between()
            .gap(px(12.))
            .when(!self.embedded, |v| v.px(px(24.)))
            .pt(px(20.))
            .child(
                label(
                    if self.cloud {
                        "All cloud machines".to_owned()
                    } else if self.project_scope {
                        (self
                            .properties
                            .project
                            .as_ref()
                            .map(|p| p.label.clone())
                            .unwrap_or_else(|| "This project".into()))
                        .to_string()
                    } else {
                        crate::localization::text("usage-usage_dashboard_all_projects", cx).into()
                    },
                    12.,
                )
                .text_color(rgb(MUTED)),
            )
            .child(
                row()
                    .flex_none()
                    .gap(px(8.))
                    .child(sources)
                    .when(!self.cloud, |row| row.child(scope))
                    .child(periods)
                    .child(refresh),
            );
        let mut root = column()
            .track_focus(&self.root_focus)
            .key_context("UsageDashboard")
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && (!this.embedded || this.provider_open) {
                    this.escape(window, cx);
                    cx.stop_propagation();
                }
            }))
            .w_full()
            .h_full()
            .when(!self.embedded, |v| v.bg(rgb(BG)))
            .min_w_0()
            .min_h_0()
            .text_color(rgb(TEXT))
            .text_size(px(14.))
            .line_height(px(18.9))
            .when(!self.embedded, |v| {
                v.child(
                    row()
                        .flex_none()
                        .h(px(48.))
                        .px(px(20.))
                        .border_b_1()
                        .border_color(rgb(BORDER))
                        .child(
                            label(tr(cx, msg::usage::usage_dashboard_usage), 14.)
                                .font_weight(FontWeight::MEDIUM),
                        ),
                )
            })
            .child(controls);
        if self.cloud {
            let body = self.cloud_usage_body(wide, window, cx);
            return root.child(self.scroll_view(body, cx)).into_any_element();
        }
        if self.report_error.is_some() && report.is_some() {
            root = root.child(
                label(
                    format!(
                        "Showing saved usage. Refresh failed: {}",
                        self.report_error.as_deref().unwrap()
                    ),
                    12.,
                )
                .when(!self.embedded, |v| v.mx(px(16.)))
                .mt(px(12.))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(6.))
                .bg(rgb(0x291f11))
                .text_color(rgb(0xe7c275)),
            );
        }
        if let Some(report) = report {
            let mut body = column()
                .flex_none()
                .w_full()
                .min_w_0()
                .gap(px(24.))
                .when(!self.embedded, |v| v.pl(px(24.)).pr(px(32.)))
                .when(self.embedded, |v| v.pr(px(8.)))
                .py(px(24.));
            body = body
                .child(self.usage_chart(&report, wide, window, cx))
                .child(self.metrics(&report, wide))
                .children(self.budgets(cx))
                .child(self.limits(wide, cx))
                .child(self.contributors(&report, window, cx))
                .child(self.sessions(&report, window, cx));
            body = body.child(
                row()
                    .justify_between()
                    .text_size(px(10.))
                    .line_height(px(13.5))
                    .text_color(rgb(MUTED))
                    .child(format!(
                        "{} sources detected",
                        report.sources.iter().filter(|s| s.detected).count()
                    ))
                    .child(if refreshing {
                        crate::localization::text("chat-chat_composer_updating", cx).into()
                    } else {
                        (format!(
                            "Updated {}",
                            report
                                .generated_at
                                .with_timezone(&Local)
                                .format("%-I:%M %p")
                        ))
                        .to_string()
                    }),
            );
            root = root.child(self.scroll_view(body, cx));
        } else if refreshing {
            root = root.child(self.skeleton(wide));
        } else {
            root = root.child(
                column()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap(px(12.))
                    .px(px(24.))
                    .child(
                        label(
                            self.report_error
                                .clone()
                                .unwrap_or_else(|| "No usage has been recorded yet.".into()),
                            14.,
                        )
                        .text_color(rgb(MUTED)),
                    )
                    .child(
                        self.text_button(
                            "usage-retry",
                            "Refresh usage",
                            false,
                            Action::Refresh,
                            cx,
                        )
                        .h(px(28.))
                        .border_1()
                        .border_color(rgb(BORDER)),
                    ),
            );
        }
        root.into_any_element()
    }
    fn skeleton(&self, wide: bool) -> AnyElement {
        let mut blocks = row().gap(px(8.));
        for _ in 0..if wide { 4 } else { 2 } {
            blocks = blocks.child(
                div()
                    .flex_1()
                    .h(px(96.))
                    .rounded(px(6.))
                    .bg(style::frame_bg().opacity(0.4)),
            );
        }
        column()
            .flex_1()
            .min_h_0()
            .when(!self.embedded, |v| v.px(px(24.)))
            .py(px(24.))
            .gap(px(24.))
            .child(
                div()
                    .h(px(288.))
                    .rounded(px(6.))
                    .bg(style::frame_bg().opacity(0.3)),
            )
            .child(blocks)
            .child(
                div()
                    .h(px(208.))
                    .rounded(px(6.))
                    .bg(style::frame_bg().opacity(0.2)),
            )
            .into_any_element()
    }
    fn usage_chart(
        &mut self,
        report: &Overview,
        wide: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut title = row().gap(px(8.)).flex_1().min_w_0().child(
            label(tr(cx, msg::usage::usage_dashboard_daily_usage), 14.)
                .font_weight(FontWeight::MEDIUM),
        );
        if let Some((_, _, range)) = self.range.clone() {
            title = title.child(self.text_button(
                "usage-clear-day",
                &format!("{range} · Clear"),
                false,
                Action::ClearDay,
                cx,
            ));
        }
        let choice = row()
            .p(px(2.))
            .rounded(px(6.))
            .bg(style::frame_bg().opacity(0.6))
            .child(
                self.text_button(
                    "usage-measure-tokens",
                    "Tokens",
                    !self.cost,
                    Action::Measure(false),
                    cx,
                )
                .px(px(10.)),
            )
            .child(
                self.text_button(
                    "usage-measure-cost",
                    "Cost",
                    self.cost,
                    Action::Measure(true),
                    cx,
                )
                .px(px(10.)),
            );
        let total = if self.cost {
            money(report.summary.cost_usd)
        } else {
            tokens(report.summary.tokens.total())
        };
        let hint = if self.cloud && self.cost {
            "Estimated from cloud agent usage at published model rates. Actual billing may vary."
                .into()
        } else if self.cloud {
            format!(
                "{} usage records across cloud machines in this period.",
                report.summary.record_count
            )
        } else if self.cost {
            "Estimated from local usage at published provider rates. Actual billing may vary."
                .into()
        } else {
            format!(
                "{} locally observed usage records in this period.",
                report.summary.record_count
            )
        };
        let lead = column()
            .when(wide, |v| v.w(px(320.)).flex_none())
            .min_w_0()
            .child(
                row()
                    .gap(px(8.))
                    .child(div().size(px(6.)).rounded(px(2.)).bg(rgb(0x89ca21)))
                    .child(
                        label(
                            if self.cost && self.cloud {
                                "ESTIMATED MODEL COST"
                            } else if self.cost {
                                "ESTIMATED API COST"
                            } else {
                                "PROCESSED TOKENS"
                            },
                            10.,
                        )
                        .text_color(rgb(MUTED)),
                    ),
            )
            .child(
                label(total, 36.)
                    .line_height(px(40.))
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(
                label(hint, 11.)
                    .line_height(px(17.875))
                    .mt(px(4.))
                    .max_w(px(320.))
                    .text_color(rgb(MUTED)),
            );
        let mut source_rows = report.by_source.clone();
        source_rows.sort_by(|a, b| {
            let value = |r: &Group| {
                if self.cost {
                    r.summary.cost_usd.unwrap_or(0.)
                } else {
                    r.summary.tokens.total() as f64
                }
            };
            value(b).total_cmp(&value(a))
        });
        source_rows.truncate(5);
        let denom = source_rows
            .iter()
            .map(|g| {
                if self.cost {
                    g.summary.cost_usd.unwrap_or(0.)
                } else {
                    g.summary.tokens.total() as f64
                }
            })
            .sum::<f64>()
            .max(1.);
        let mut sources = div()
            .grid()
            .grid_cols(if window.viewport_size().width >= px(640.) {
                2
            } else {
                1
            })
            .gap_x(px(24.))
            .gap_y(px(16.));
        for (rank, source) in source_rows.iter().enumerate() {
            let n = if self.cost {
                source.summary.cost_usd.unwrap_or(0.)
            } else {
                source.summary.tokens.total() as f64
            };
            sources = sources.child(
                column()
                    .min_w_0()
                    .gap(px(6.))
                    .child(
                        row()
                            .gap(px(12.))
                            .justify_between()
                            .child(
                                label(source.label.clone(), 12.)
                                    .truncate()
                                    .text_color(rgb(MUTED)),
                            )
                            .child(
                                label(
                                    if self.cost {
                                        money(source.summary.cost_usd)
                                    } else {
                                        tokens(source.summary.tokens.total())
                                    },
                                    12.,
                                )
                                .flex_none(),
                            ),
                    )
                    .child(if self.cloud {
                        dither_meter((n / denom) as f32, share_color(rank))
                    } else {
                        div()
                            .h(px(4.))
                            .w_full()
                            .rounded_full()
                            .overflow_hidden()
                            .bg(style::frame_bg())
                            .child(
                                div()
                                    .h_full()
                                    .w(relative((n / denom).clamp(0., 1.) as f32))
                                    .rounded_full()
                                    .bg(rgb(TEXT).opacity(0.7)),
                            )
                    }),
            );
        }
        let right = column()
            .flex_1()
            .min_w_0()
            .child(
                row()
                    .justify_between()
                    .mb(px(12.))
                    .text_color(rgb(MUTED))
                    .child(label(
                        match (self.cloud, self.cost) {
                            (true, true) => "COST BY MODEL",
                            (true, false) => "TOKENS BY MODEL",
                            (false, true) => "COST BY SOURCE",
                            (false, false) => "TOKENS BY SOURCE",
                        },
                        10.,
                    ))
                    .child(label(
                        format!(
                            "{} active {}",
                            source_rows.len(),
                            match (self.cloud, source_rows.len() == 1) {
                                (true, true) => "model",
                                (true, false) => "models",
                                (false, true) => "source",
                                (false, false) => "sources",
                            }
                        ),
                        10.,
                    )),
            )
            .child(sources);
        let summary = if wide {
            row()
                .items_end()
                .gap(px(24.))
                .child(lead)
                .child(right)
                .into_any_element()
        } else {
            column()
                .gap(px(24.))
                .child(lead)
                .child(right)
                .into_any_element()
        };
        let mut plot = card()
            .p(px(16.))
            .id("usage-plot-card")
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered && (this.hovered.is_some() || this.hover_cursor.is_some()) {
                    this.hovered = None;
                    this.hover_cursor = None;
                    cx.notify();
                }
            }));
        if report.groups.is_empty() {
            plot = plot.child(
                row()
                    .h(px(256.))
                    .justify_center()
                    .text_color(rgb(MUTED))
                    .child(tr(cx, msg::usage::usage_dashboard_no_usage_in_this_period)),
            );
        } else {
            let mut legend = row()
                .h(px(14.85))
                .px(px(4.))
                .gap(px(16.))
                .mb(px(12.))
                .font_family("Geist Mono");
            let entries = if self.cost {
                vec![("Estimated cost", 0x358ff3)]
            } else {
                vec![
                    ("Input", 0x358ff3),
                    ("Output", 0x28d26e),
                    ("Cache", 0x966eff),
                    ("Reasoning", 0xff9632),
                ]
            };
            for (name, color) in entries {
                legend = legend.child(
                    row()
                        .gap(px(6.))
                        .child(div().size(px(8.)).rounded(px(1.)).bg(rgb(color)))
                        .child(label(name, 11.).text_color(rgb(MUTED))),
                );
            }
            plot = plot
                .child(legend)
                .child(self.chart(&report.groups, window, cx));
            let mut foot = row()
                .gap(px(12.))
                .mt(px(8.))
                .h(px(40.))
                .px(px(4.))
                .border_t_1()
                .border_color(rgb(BORDER))
                .text_size(px(11.))
                .line_height(px(14.85));
            if let Some((index, group)) = self.hovered.and_then(|i| {
                report
                    .groups
                    .get(report.groups.len().saturating_sub(90) + i)
                    .map(|g| (i, g))
            }) {
                foot = foot
                    .child(
                        label(group.label.clone(), 11.)
                            .font_weight(FontWeight::MEDIUM)
                            .min_w_0()
                            .truncate(),
                    )
                    .child(
                        label(
                            format!(
                                "{} · {}",
                                tokens(group.summary.tokens.total()),
                                money(group.summary.cost_usd)
                            ),
                            11.,
                        )
                        .font_features(table::tabular())
                        .text_color(rgb(MUTED))
                        .ml_auto()
                        .flex_none(),
                    )
                    .child(
                        self.text_button(
                            "usage-view-day",
                            "View day",
                            false,
                            Action::Day(index),
                            cx,
                        )
                        .h_auto()
                        .px(px(6.))
                        .py(px(4.))
                        .text_size(px(11.))
                        .line_height(px(14.85))
                        .font_weight(FontWeight::MEDIUM),
                    );
            } else {
                foot = foot.child(
                    label(
                        tr(
                            cx,
                            msg::usage::usage_dashboard_hover_the_chart_for_a_daily_breakdown,
                        ),
                        11.,
                    )
                    .text_color(rgb(MUTED)),
                );
            }
            plot = plot.child(foot);
        }
        frame()
            .child(
                row()
                    .h(px(44.))
                    .px(px(12.))
                    .gap(px(12.))
                    .child(title)
                    .child(choice),
            )
            .child(
                column()
                    .gap(px(4.))
                    .child(card().p(px(20.)).child(summary))
                    .child(plot),
            )
            .into_any_element()
    }
    fn metrics(&self, report: &Overview, wide: bool) -> AnyElement {
        let summary = &report.summary;
        let previous = report.previous_summary.as_ref();
        let rows = [
            (
                "Cost",
                money(summary.cost_usd),
                match summary.cost_status {
                    CostStatus::Partial => "Some models are unpriced",
                    CostStatus::Unknown => "Pricing unavailable",
                    CostStatus::Known => "Estimated from local usage",
                }
                .into(),
                delta(summary.cost_usd, previous.and_then(|s| s.cost_usd)),
            ),
            (
                "Tokens",
                tokens(summary.tokens.total()),
                format!(
                    "{} in · {} out",
                    tokens(summary.tokens.input_tokens),
                    tokens(summary.tokens.output_tokens)
                ),
                delta(
                    Some(summary.tokens.total() as f64),
                    previous.map(|s| s.tokens.total() as f64),
                ),
            ),
            (
                "Cache reads",
                tokens(summary.tokens.cache_read_tokens),
                format!(
                    "{}% of observed input",
                    ((summary.tokens.cache_read_tokens as f64
                        / (summary
                            .tokens
                            .input_tokens
                            .saturating_add(summary.tokens.cache_read_tokens)
                            .max(1) as f64))
                        * 100.)
                        .round() as u64
                ),
                delta(
                    Some(summary.tokens.cache_read_tokens as f64),
                    previous.map(|s| s.tokens.cache_read_tokens as f64),
                ),
            ),
            (
                "Active sessions",
                report.session_count.to_string(),
                format!("{} usage records", summary.record_count),
                delta(
                    Some(report.session_count as f64),
                    report.previous_session_count.map(|s| s as f64),
                ),
            ),
        ];
        let mut content = div().grid().grid_cols(if wide { 4 } else { 2 }).gap(px(4.));
        for (name, value, hint, change) in rows {
            content = content.child(
                card()
                    .min_h(px(96.))
                    .p(px(16.))
                    .child(
                        row()
                            .gap(px(8.))
                            .justify_between()
                            .text_color(rgb(MUTED))
                            .child(label(name, 11.).font_weight(FontWeight::MEDIUM))
                            .when_some(change, |v, d| v.child(label(d, 10.))),
                    )
                    .child(
                        label(value, 20.)
                            .line_height(px(28.))
                            .font_weight(FontWeight::MEDIUM)
                            .mt(px(8.))
                            .truncate(),
                    )
                    .child(
                        label(hint, 10.)
                            .text_color(rgb(MUTED))
                            .mt(px(8.))
                            .truncate(),
                    ),
            );
        }
        frame().child(content).into_any_element()
    }
    fn limits(&self, wide: bool, cx: &mut Context<Self>) -> AnyElement {
        let mut cards = div().grid().grid_cols(if wide { 2 } else { 1 }).gap(px(4.));
        for (harness, _, name, art) in PROVIDERS {
            let mut matched: Vec<&zuse_protocol::AgentAccount> = self
                .accounts
                .accounts
                .iter()
                .filter(|a| a.harness == harness)
                .collect();
            if !matched.iter().any(|a| a.active) {
                matched.clear();
            }
            matched.sort_by_key(|a| !a.active);
            let multi = matched.len() > 1;
            let entries: Vec<(String, Option<&zuse_protocol::AgentAccount>)> = if matched.is_empty()
            {
                vec![(name.to_owned(), None)]
            } else {
                let short: Vec<String> = matched
                    .iter()
                    .map(|a| {
                        a.display_name
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .or_else(|| a.email.as_deref().and_then(|e| e.split('@').next()))
                            .filter(|s| !s.is_empty())
                            .unwrap_or(&a.id)
                            .to_owned()
                    })
                    .collect();
                let unique_short = short
                    .iter()
                    .enumerate()
                    .all(|(i, tag)| !tag.is_empty() && !short[..i].contains(tag));
                matched
                    .into_iter()
                    .zip(short)
                    .map(|(account, tag)| {
                        let title = if multi {
                            let suffix = if unique_short {
                                tag
                            } else {
                                account
                                    .email
                                    .as_deref()
                                    .map(zuse_protocol::presentation::masked_email)
                                    .unwrap_or(tag)
                            };
                            format!("{name} · {suffix}")
                        } else {
                            name.to_owned()
                        };
                        (title, Some(account))
                    })
                    .collect()
            };
            for (title, account) in entries {
                let primary = account.and_then(|a| a.usage_windows.first());
                let mut info = column().flex_1().min_w_0();
                let mut heading = row().justify_between().gap(px(12.)).child(
                    column()
                        .min_w_0()
                        .child(label(title, 12.).font_weight(FontWeight::MEDIUM))
                        .child(
                            label(
                                account
                                    .and_then(|a| a.plan_label.clone())
                                    .or_else(|| primary.map(|w| w.label.clone()))
                                    .unwrap_or_else(|| "Usage limits".into()),
                                10.,
                            )
                            .truncate()
                            .text_color(rgb(MUTED)),
                        ),
                );
                let right = column()
                    .items_end()
                    .flex_none()
                    .child(
                        label(
                            primary
                                .map(|w| {
                                    format!(
                                        "{:.0}% left",
                                        (1. - w.used_fraction.clamp(0., 1.)) * 100.
                                    )
                                })
                                .unwrap_or_else(|| "—".into()),
                            14.,
                        )
                        .line_height(px(20.))
                        .font_weight(FontWeight::MEDIUM),
                    )
                    .child(
                        label(
                            primary
                                .and_then(|w| w.resets_at)
                                .map(|at| {
                                    at.with_timezone(&Local)
                                        .format("%b %-d, %-I:%M %p")
                                        .to_string()
                                })
                                .unwrap_or_else(|| {
                                    if primary.is_some() {
                                        "No reset".into()
                                    } else {
                                        "Usage unavailable".into()
                                    }
                                }),
                            10.,
                        )
                        .text_color(rgb(MUTED)),
                    );
                heading = heading.child(right);
                info = info.child(heading);
                if let Some(primary) = primary {
                    info = info.child(meter(primary.used_fraction).mt(px(8.)));
                } else if let Some(error) = account
                    .and_then(|a| a.usage_error.as_deref())
                    .or(self.limits_error.as_deref())
                {
                    info = info.child(
                        label(error.to_owned(), 10.)
                            .text_color(rgb(MUTED))
                            .mt(px(4.)),
                    );
                }
                cards = cards.child(
                    card().min_h(px(80.)).p(px(12.)).child(
                        row()
                            .gap(px(12.))
                            .child(
                                row()
                                    .size(px(32.))
                                    .flex_none()
                                    .justify_center()
                                    .rounded(px(6.))
                                    .bg(style::frame_bg().opacity(0.45))
                                    .child(icon(art).size(px(16.))),
                            )
                            .child(info),
                    ),
                );
            }
        }
        frame()
            .child(
                row()
                    .px(px(12.))
                    .py(px(8.))
                    .justify_between()
                    .child(
                        label(tr(cx, msg::usage::usage_dashboard_plan_limits), 14.)
                            .font_weight(FontWeight::MEDIUM),
                    )
                    .child(
                        label(
                            tr(cx, msg::usage::usage_dashboard_live_provider_allowance),
                            11.,
                        )
                        .text_color(rgb(MUTED)),
                    ),
            )
            .child(cards)
            .into_any_element()
    }
    /// Each budget's month against its limit. Nothing without a budget.
    pub(super) fn budgets(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let status = self.budgets.as_ref()?;
        let interns = &self.properties.interns;
        let rows = crate::budgets::usage_rows(status, |id| {
            let intern = interns.iter().find(|intern| intern.id == id)?;
            Some(intern.label.clone())
        });
        if rows.is_empty() {
            return None;
        }
        let mut list = card();
        for (index, (name, budget)) in rows.into_iter().enumerate() {
            let limit = budget.limit_micros;
            let spent = zuse_protocol::budget::dollars(budget.spent_micros);
            let figure = match limit {
                Some(limit) => format!("{spent} of {}", crate::budgets::amount(limit)),
                None => spent,
            };
            let day = budget.scope == zuse_protocol::budget::BudgetScope::Intern;
            let tone: Hsla = if budget.reached() {
                style::destructive_text()
            } else if budget.warned() {
                rgb(0xe2b876).into()
            } else {
                crate::cloud_settings::kit::accent()
            };
            let fraction = limit.map(|limit| match limit {
                0 => 1.,
                limit => budget.spent_micros as f32 / limit as f32,
            });
            list = list.child(
                row()
                    .min_h(px(52.))
                    .px(px(16.))
                    .py(px(8.))
                    .gap(px(24.))
                    .justify_between()
                    .when(index > 0, |v| {
                        v.border_t_1().border_color(rgb(BORDER).opacity(0.6))
                    })
                    .child(
                        column()
                            .min_w_0()
                            .child(label(name, 12.).font_weight(FontWeight::MEDIUM).truncate())
                            .child(
                                label(crate::budgets::detail(budget, status), 11.)
                                    .text_color(rgb(MUTED))
                                    .truncate(),
                            ),
                    )
                    .child(
                        column()
                            .flex_none()
                            .w(px(240.))
                            .gap(px(6.))
                            .items_end()
                            .child(label(
                                if day {
                                    format!("{figure} today")
                                } else {
                                    figure
                                },
                                12.,
                            ))
                            .when_some(fraction, |v, fraction| {
                                v.child(div().w_full().child(
                                    crate::cloud_settings::kit::meter_colored(
                                        fraction.clamp(0., 1.),
                                        4.,
                                        tone,
                                    ),
                                ))
                            }),
                    ),
            );
        }
        let mut note = tr(cx, msg::usage::usage_dashboard_budgets_estimated).to_string();
        if status.partial {
            note = format!(
                "{note} {}",
                tr(cx, msg::usage::usage_dashboard_budgets_partial)
            );
        }
        Some(
            frame()
                .child(
                    row()
                        .px(px(12.))
                        .py(px(8.))
                        .justify_between()
                        .child(
                            label(tr(cx, msg::usage::usage_dashboard_budgets), 14.)
                                .font_weight(FontWeight::MEDIUM),
                        )
                        .child(
                            label(format!("Resets {}", crate::budgets::reset_day(status)), 11.)
                                .text_color(rgb(MUTED)),
                        ),
                )
                .child(list)
                .child(
                    label(note, 11.)
                        .px(px(12.))
                        .py(px(8.))
                        .text_color(rgb(MUTED)),
                )
                .into_any_element(),
        )
    }
    fn contributors(
        &mut self,
        report: &Overview,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut tabs = row()
            .p(px(2.))
            .rounded(px(6.))
            .bg(style::frame_bg().opacity(0.6));
        for (i, name) in ["Providers", "Models", "Projects"].iter().enumerate() {
            tabs = tabs.child(self.text_button(
                format!("usage-contributor-{i}"),
                name,
                self.contributor == i,
                Action::Contributors(i),
                cx,
            ));
        }
        let (mut rows, previous, title) = match self.contributor {
            1 => (report.by_model.clone(), &report.previous_by_model, "Model"),
            2 => (
                report.by_project.clone(),
                &report.previous_by_project,
                "Project",
            ),
            _ => (
                report.by_source.clone(),
                &report.previous_by_source,
                "Provider",
            ),
        };
        rows.sort_by_key(|r| std::cmp::Reverse(r.summary.tokens.total()));
        let total = rows
            .iter()
            .map(|r| r.summary.tokens.total() as f64)
            .sum::<f64>()
            .max(1.);
        let count = rows.len();
        if !self.expanded {
            rows.truncate(5);
        }
        let headers = [title.into(), "Share".into(), "Tokens".into(), "Cost".into()];
        let mut values = Vec::new();
        for group in rows {
            let previous = previous.iter().find(|p| p.key == group.key);
            let change = delta(
                Some(group.summary.tokens.total() as f64),
                previous.map(|p| p.summary.tokens.total() as f64),
            );
            let share = format!(
                "{}{}",
                format::share(group.summary.tokens.total() as f64 / total * 100.),
                change.map(|d| format!(" · {d}")).unwrap_or_default()
            );
            values.push([
                group.label,
                share,
                tokens(group.summary.tokens.total()),
                money(group.summary.cost_usd),
            ]);
        }
        let columns = table::Columns::auto(&headers, &values, window);
        let mut table = column()
            .w_full()
            .min_w(px(columns.minimum))
            .child(table::heading(headers, columns.widths));
        if values.is_empty() {
            table = table.child(
                row().h(px(64.)).justify_center().child(
                    label(
                        tr(cx, msg::usage::usage_dashboard_no_contributors_found),
                        12.,
                    )
                    .text_color(rgb(MUTED)),
                ),
            );
        }
        let count_visible = values.len();
        for (i, values) in values.into_iter().enumerate() {
            table = table.child(table::cells(
                values,
                columns.widths,
                false,
                i + 1 == count_visible,
            ));
        }
        let mut result = frame()
            .child(
                row()
                    .h(px(44.))
                    .px(px(12.))
                    .justify_between()
                    .child(
                        label(tr(cx, msg::usage::usage_dashboard_breakdown), 14.)
                            .font_weight(FontWeight::MEDIUM),
                    )
                    .child(tabs),
            )
            .child(
                card().overflow_hidden().child(
                    div()
                        .id("usage-contributors-table")
                        .w_full()
                        .overflow_x_scroll()
                        .child(table),
                ),
            );
        if count > 5 {
            let expanded = self.expanded;
            result = result.child(row().p(px(8.)).justify_center().child(self.text_button(
                "usage-expand-contributors",
                &if expanded {
                    "Show less".into()
                } else {
                    format!("View all {count}")
                },
                false,
                Action::Expand,
                cx,
            )));
        }
        result.into_any_element()
    }
    fn sessions(
        &mut self,
        report: &Overview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let heading = self
            .button(
                "usage-sessions-toggle",
                "Sessions",
                false,
                Action::ToggleSessions,
                cx,
            )
            .h_auto()
            .w_full()
            .px(px(16.))
            .py(px(12.))
            .justify_between()
            .child(
                column()
                    .items_start()
                    .child(
                        label(tr(cx, msg::native::sessions), 14.)
                            .line_height(px(20.))
                            .font_weight(FontWeight::MEDIUM),
                    )
                    .child(
                        label(format!("{} in this period", report.session_count), 10.)
                            .text_color(rgb(MUTED)),
                    ),
            )
            .child(
                icon(if self.sessions_open {
                    "alt-arrow-up"
                } else {
                    "alt-arrow-down"
                })
                .size(px(16.)),
            );
        let mut result = frame().child(heading);
        if self.sessions_open {
            let provider = self.provider_filter(window, cx);
            let search = row()
                .flex_1()
                .min_w_0()
                .h(px(28.))
                .px(px(10.))
                .gap(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(rgb(BORDER))
                .bg(style::card_bg())
                .child(icon("magnifer").size(px(14.)).text_color(rgb(MUTED)))
                .child(self.query.clone());
            result = result.child(
                row()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(8.))
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .child(search)
                    .child(provider),
            );
            if self.page_error.is_some() {
                result = result.child(
                    label(
                        tr(cx, msg::usage::usage_dashboard_could_not_load_sessions_change_a_filter_or_try_again),
                        12.,
                    )
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .px(px(12.))
                    .py(px(8.))
                    .text_color(palette::tone(
                        hsla(0., 0.921, 0.604, 1.),
                        hsla(0., 0.742, 0.529, 1.),
                    )),
                );
            }
            let mut headers = row()
                .h(px(28.))
                .border_b_1()
                .border_color(rgb(BORDER))
                .child(
                    label(tr(cx, msg::usage::usage_dashboard_session), 12.)
                        .line_height(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(MUTED))
                        .w(relative(0.46))
                        .flex_none()
                        .px(px(8.)),
                );
            for (id, name, sort) in [
                ("active", "Last active", SessionSort::LastActive),
                ("tokens", "Tokens", SessionSort::Tokens),
                ("cost", "Cost", SessionSort::Cost),
            ] {
                let active = std::mem::discriminant(&self.sort) == std::mem::discriminant(&sort);
                headers = headers.child(
                    self.text_button(
                        format!("usage-sort-{id}"),
                        name,
                        false,
                        Action::Sort(sort),
                        cx,
                    )
                    .w(relative(0.18))
                    .flex_none()
                    .min_w_0()
                    .justify_end()
                    .h(px(28.))
                    .px(px(8.))
                    .text_size(px(12.))
                    .line_height(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .whitespace_nowrap()
                    .child(
                        icon(if active {
                            "alt-arrow-down"
                        } else {
                            "alt-arrow-up"
                        })
                        .size(px(14.))
                        .ml(px(4.))
                        .when(!active, |v| v.opacity(0.3)),
                    ),
                );
            }
            result = result.child(headers);
            let mut body = column().w_full();
            let loading = self.pending(Kind::Sessions);
            let mut has_rows = false;
            if let Some(page) = self.page.as_ref() {
                has_rows = !page.rows.is_empty();
                for (i, group) in page.rows.iter().enumerate() {
                    body = body.child(table::cells(
                        [
                            group.label.clone(),
                            date(group),
                            tokens(group.summary.tokens.total()),
                            money(group.summary.cost_usd),
                        ],
                        [0.46, 0.18, 0.18, 0.18],
                        true,
                        i + 1 == page.rows.len(),
                    ));
                }
            } else if loading {
                has_rows = true;
                body = body.child(
                    row().h(px(80.)).justify_center().child(
                        label(tr(cx, msg::usage::usage_dashboard_loading_sessions), 12.)
                            .text_color(rgb(MUTED)),
                    ),
                );
            }
            if has_rows {
                result = result.child(
                    body.relative()
                        .rounded(px(12.))
                        .overflow_hidden()
                        .bg(style::card_bg())
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .rounded(px(12.))
                                .border_1()
                                .border_color(rgb(BORDER)),
                        ),
                );
            }
            let total = self
                .page
                .as_ref()
                .map(|p| p.total)
                .unwrap_or(report.session_count);
            let page = self.offset / 10;
            let back = self
                .button(
                    "usage-page-back",
                    "Previous page",
                    false,
                    Action::Page(self.offset.saturating_sub(10)),
                    cx,
                )
                .size(px(28.))
                .px_0()
                .border_1()
                .border_color(rgb(BORDER))
                .bg(style::card_bg())
                .child(icon("alt-arrow-left").size(px(16.)))
                .when(page == 0 || loading, |v| v.opacity(0.5).tab_index(-1));
            let next_offset = self.page.as_ref().and_then(|p| p.next_offset);
            let next = self
                .button(
                    "usage-page-next",
                    "Next page",
                    false,
                    Action::Page(next_offset.unwrap_or(self.offset)),
                    cx,
                )
                .size(px(28.))
                .px_0()
                .border_1()
                .border_color(rgb(BORDER))
                .bg(style::card_bg())
                .child(icon("alt-arrow-right").size(px(16.)))
                .when(next_offset.is_none() || loading, |v| {
                    v.opacity(0.5).tab_index(-1)
                });
            result = result.child(
                row()
                    .justify_between()
                    .px(px(8.))
                    .py(px(8.))
                    .child(
                        label(
                            format!(
                                "{} of {}",
                                if total == 0 {
                                    "0".into()
                                } else {
                                    format!("{}–{}", self.offset + 1, (self.offset + 10).min(total))
                                },
                                total
                            ),
                            11.,
                        )
                        .text_color(rgb(MUTED)),
                    )
                    .child(row().gap(px(4.)).child(back).child(next)),
            );
        }
        result.into_any_element()
    }
}
fn meter(fraction: f32) -> Div {
    let mut bar = row().w_full().h(px(16.)).gap(px(2.));
    let filled = (fraction.clamp(0., 1.) * 38.).ceil();
    for i in 0..38 {
        bar = bar.child(
            div()
                .flex_1()
                .h_full()
                .rounded(px(2.))
                .bg(if (i as f32) < filled {
                    rgb(if fraction >= 0.8 { 0xfcd34d } else { 0x89ca21 })
                        .opacity(if fraction >= 0.8 { 0.65 } else { 0.7 })
                } else {
                    rgb(MUTED).opacity(0.16)
                }),
        );
    }
    bar
}
