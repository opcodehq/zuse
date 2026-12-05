//! Zuse Review inside the pull request pane: one button, live progress while it runs, and
//! the result posted to GitHub as a pull request review (it then shows in Feedback and the
//! checks list). Mirrors apps/web-solid/src/features/reviews/PullRequestReview.tsx.
use crate::{state::AppState, theme::Theme};
use gpui::{
    Context, Entity, EventEmitter, IntoElement, Render, SharedString, Task, Window, div,
    prelude::*, px,
};
use serde_json::{Value, json};
use zuse_protocol::{AgentAccount, AgentAuthKind, HarnessId, code_review::*};
use zuse_rpc::methods;

/// Emitted when a run finishes and posts to GitHub, so the pane reloads the PR.
pub struct ReviewPosted;

/// Emitted when a finding is clicked: show it in the Code tab at its line.
pub struct OpenFinding {
    pub path: String,
    pub start: u32,
    pub end: u32,
}

/// A finding from the run's local report; whether it's resolved comes from its GitHub thread.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FindingRow {
    id: String,
    title: String,
    severity: String,
    path: String,
    /// The flagged range; the Code tab opens at its first line and highlights it.
    line: u32,
    end: u32,
    lines: String,
}

const SEVERITY_ORDER: [&str; 4] = ["critical", "high", "medium", "low"];

/// Findings as rows, worst first. Same shape as the web section's `findingRows`.
pub(crate) fn finding_rows(report: &Value) -> Vec<FindingRow> {
    let mut rows: Vec<(usize, FindingRow)> = report["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let c = &f["candidate"];
            let path = c["location"]["path"].as_str()?.to_owned();
            let start = c["location"]["start_line"].as_u64()? as u32;
            let end = c["location"]["end_line"]
                .as_u64()
                .map_or(start, |e| e as u32);
            let severity = c["severity"].as_str().unwrap_or("low");
            let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
            let mut label = severity.to_owned();
            if let Some(first) = label.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            Some((
                SEVERITY_ORDER
                    .iter()
                    .position(|s| *s == severity)
                    .unwrap_or(SEVERITY_ORDER.len()),
                FindingRow {
                    id: f["id"].as_str()?.to_owned(),
                    title: c["title"].as_str().unwrap_or_default().to_owned(),
                    severity: label,
                    lines: if start == end {
                        format!("{name} · Line {start}")
                    } else {
                        format!("{name} · Lines {start}-{end}")
                    },
                    path,
                    line: start,
                    end,
                },
            ))
        })
        .collect();
    rows.sort_by_key(|(rank, _)| *rank);
    rows.into_iter().map(|(_, row)| row).collect()
}

/// IDs of findings whose GitHub thread was resolved (matched by the comment's marker).
pub(crate) fn resolved_findings(
    threads: &[zuse_protocol::ChangeRequestReviewThread],
) -> std::collections::HashSet<String> {
    threads
        .iter()
        .filter(|t| t.is_resolved)
        .flat_map(|t| &t.comments)
        .filter_map(|c| {
            let rest = c.body.split("zuse-finding:").nth(1)?;
            let id = rest
                .split(|ch: char| ch.is_whitespace() || ch == '-')
                .next()?;
            (!id.is_empty()).then(|| id.to_owned())
        })
        .collect()
}

/// The reviewer's summary cut to its first sentence, kept short.
pub(crate) fn headline(summary: Option<&str>) -> String {
    let text = summary
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let first = text
        .char_indices()
        .find(|&(i, ch)| {
            matches!(ch, '.' | '!' | '?')
                && text[i + 1..].chars().next().is_none_or(char::is_whitespace)
        })
        .map_or(text.as_str(), |(i, _)| &text[..=i]);
    if first.chars().count() > 120 {
        let cut: String = first.chars().take(119).collect();
        format!("{}…", cut.trim_end())
    } else {
        first.to_owned()
    }
}

type Choice = (ReviewBackend, Option<String>);

pub struct PullRequestReview {
    state: Entity<AppState>,
    url: String,
    device: Option<String>,
    pub(crate) head: Option<String>,
    /// Findings resolved on GitHub; the pane sets this from the PR's review threads.
    pub(crate) resolved: std::collections::HashSet<String>,
    findings: Vec<FindingRow>,
    findings_for: Option<String>,
    open: bool,
    menu_open: bool,
    picked: Option<Choice>,
    accounts: Vec<AgentAccount>,
    runs: Vec<ReviewRun>,
    installed: Option<bool>,
    setup_message: Option<String>,
    starting: bool,
    notice: Option<String>,
    /// A start whose reply was lost; retrying reuses its ID so it can't run twice.
    unconfirmed: Option<StartReview>,
    last_seen: Option<(String, ReviewStage)>,
    poll: Option<Task<()>>,
    action: Option<Task<()>>,
}

impl EventEmitter<ReviewPosted> for PullRequestReview {}
impl EventEmitter<OpenFinding> for PullRequestReview {}

fn harness(backend: ReviewBackend) -> HarnessId {
    match backend {
        ReviewBackend::Codex => HarnessId::Codex,
        ReviewBackend::Claude => HarnessId::ClaudeCode,
    }
}
fn backend_name(backend: ReviewBackend) -> &'static str {
    match backend {
        ReviewBackend::Codex => "Codex",
        ReviewBackend::Claude => "Claude",
    }
}
fn same_pr(a: &str, b: &str) -> bool {
    a.trim_end_matches('/')
        .eq_ignore_ascii_case(b.trim_end_matches('/'))
}
fn issues(n: usize) -> String {
    format!("{n} issue{} found", if n == 1 { "" } else { "s" })
}

/// One line under the section title: what happened last, in plain words.
pub(crate) fn status_line(run: Option<&ReviewRun>, head: Option<&str>) -> String {
    let Some(run) = run else {
        return "Not reviewed yet".into();
    };
    match run.stage {
        ReviewStage::Queued => "Waiting for another review to finish".into(),
        ReviewStage::Fetching => "Getting the latest changes".into(),
        ReviewStage::Reviewing => "Reviewing the latest changes".into(),
        ReviewStage::Verifying => "Double-checking what it found".into(),
        ReviewStage::Posting => "Posting the review to GitHub".into(),
        ReviewStage::Cancelled => "Review cancelled".into(),
        ReviewStage::Failed => "Review failed".into(),
        ReviewStage::Incomplete => "The last review didn't finish".into(),
        ReviewStage::Complete => {
            if head.is_some() && run.head.is_some() && run.head.as_deref() != head {
                return "New commits since the last review".into();
            }
            let found = if run.findings == 0 {
                "No issues found".to_owned()
            } else {
                issues(run.findings)
            };
            if run.review_url.is_some() {
                format!("{found} · posted to GitHub")
            } else {
                found
            }
        }
    }
}

impl PullRequestReview {
    pub fn new(
        state: Entity<AppState>,
        url: String,
        device: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut page = Self {
            state,
            url,
            device,
            head: None,
            resolved: Default::default(),
            findings: vec![],
            findings_for: None,
            open: true,
            menu_open: false,
            picked: None,
            accounts: vec![],
            runs: vec![],
            installed: None,
            setup_message: None,
            starting: false,
            notice: None,
            unconfirmed: None,
            last_seen: None,
            poll: None,
            action: None,
        };
        page.refresh_loop(cx);
        page
    }

    fn latest(&self) -> Option<&ReviewRun> {
        self.runs.first()
    }
    fn running(&self) -> bool {
        self.latest().is_some_and(|r| r.stage.active())
    }
    fn usable(&self) -> impl Iterator<Item = &AgentAccount> {
        self.accounts
            .iter()
            .filter(|a| a.auth_kind != Some(AgentAuthKind::ApiKey) && (a.switchable || a.active))
    }
    /// The person's pick, else the last run's, else Codex on the device login. A removed
    /// account quietly falls back to the device login rather than blocking the button.
    fn choice(&self) -> Choice {
        let (backend, account) = self.picked.clone().unwrap_or_else(|| {
            self.latest().map_or((ReviewBackend::Codex, None), |r| {
                (r.request.backend, r.request.account_id.clone())
            })
        });
        let known = account
            .as_ref()
            .is_none_or(|id| self.accounts.is_empty() || self.usable().any(|a| &a.id == id));
        (backend, if known { account } else { None })
    }
    fn account_name(&self, (backend, account): &Choice) -> String {
        let found = match account {
            Some(id) => self.usable().find(|a| &a.id == id),
            None => self
                .usable()
                .find(|a| a.harness == harness(*backend) && a.active),
        };
        found
            .and_then(|a| a.email.clone().or(a.display_name.clone()))
            .unwrap_or_else(|| "signed-in account".into())
    }
    fn options(&self) -> Vec<Choice> {
        [ReviewBackend::Codex, ReviewBackend::Claude]
            .into_iter()
            .flat_map(|backend| {
                let own: Vec<Choice> = self
                    .usable()
                    .filter(|a| a.harness == harness(backend))
                    .map(|a| (backend, Some(a.id.clone())))
                    .collect();
                if own.is_empty() {
                    vec![(backend, None)]
                } else {
                    own
                }
            })
            .collect()
    }
    fn is_picked(&self, (backend, account): &Choice) -> bool {
        let (now_backend, now_account) = self.choice();
        if now_backend != *backend {
            return false;
        }
        let active = self
            .usable()
            .find(|a| a.harness == harness(*backend) && a.active)
            .map(|a| a.id.clone());
        now_account.or(active.clone()) == account.clone().or(active)
    }
    fn params(&self) -> Value {
        json!({"targetDeviceId":self.device})
    }

    fn refresh_loop(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let params = self.params();
        let executor = cx.background_executor().clone();
        self.poll = Some(cx.spawn(async move |this, cx| {
            let setup = engine
                .client()
                .call(methods::GET_CODE_REVIEW_SETUP, params.clone())
                .await;
            let _ = this.update(cx, |page, cx| {
                match setup {
                    Ok(value) => {
                        page.installed = Some(value["installed"] == true);
                        page.setup_message = value["message"].as_str().map(str::to_owned);
                    }
                    Err(_) => {
                        page.installed = Some(false);
                        page.setup_message =
                            Some("Update Zuse on this device to run reviews.".into());
                    }
                }
                cx.notify();
            });
            let mut accounts = params.clone();
            accounts["forceUsage"] = false.into();
            if let Ok(value) = engine
                .client()
                .call(methods::LIST_AGENT_ACCOUNTS, accounts)
                .await
            {
                let _ = this.update(cx, |page, cx| {
                    page.accounts =
                        serde_json::from_value(value["accounts"].clone()).unwrap_or_default();
                    cx.notify();
                });
            }
            // Fast while a run is live, slow otherwise; checked often so a new run is seen at once.
            let mut idle = u32::MAX;
            loop {
                let running = this.update(cx, |page, _| page.running()).unwrap_or(false);
                if running || idle >= 5 {
                    idle = 0;
                    let rows = engine
                        .client()
                        .call(methods::LIST_CODE_REVIEWS, params.clone())
                        .await;
                    let _ = this.update(cx, |page, cx| {
                        match rows {
                            Ok(value) => page.accept(value, cx),
                            Err(e) => page.notice = Some(format!("Couldn't load reviews: {e}")),
                        }
                        cx.notify();
                    });
                } else {
                    idle += 1;
                }
                executor.timer(std::time::Duration::from_millis(1500)).await;
                if this.upgrade().is_none() {
                    break;
                }
            }
        }));
    }

    fn accept(&mut self, value: Value, cx: &mut Context<Self>) {
        self.runs = serde_json::from_value::<Vec<ReviewRun>>(value)
            .unwrap_or_default()
            .into_iter()
            .filter(|r| same_pr(&r.request.url, &self.url))
            .collect();
        let seen = self.latest().map(|r| (r.id.clone(), r.stage));
        if self.last_seen.is_some()
            && seen != self.last_seen
            && self
                .latest()
                .is_some_and(|r| r.stage == ReviewStage::Complete && r.review_url.is_some())
        {
            cx.emit(ReviewPosted);
        }
        self.last_seen = seen;
        self.load_findings(cx);
    }

    /// A finished run's findings come from its local report on the device.
    fn load_findings(&mut self, cx: &mut Context<Self>) {
        let Some(run) = self
            .latest()
            .filter(|r| r.stage == ReviewStage::Complete && r.findings > 0)
            .map(|r| r.id.clone())
        else {
            self.findings.clear();
            self.findings_for = None;
            return;
        };
        if self.findings_for.as_deref() == Some(run.as_str()) {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.findings_for = Some(run.clone());
        let mut params = self.params();
        params["runId"] = run.clone().into();
        cx.spawn(async move |this, cx| {
            let result = engine.client().call(methods::GET_CODE_REVIEW, params).await;
            let _ = this.update(cx, |page, cx| {
                if page.findings_for.as_deref() != Some(run.as_str()) {
                    return;
                }
                match result {
                    Ok(value) => page.findings = finding_rows(&value["report"]),
                    // Try again on the next poll.
                    Err(_) => page.findings_for = None,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.starting || self.running() || self.installed != Some(true) {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let (backend, account_id) = self.choice();
        let request = match self.unconfirmed.take() {
            Some(previous) if previous.backend == backend && previous.account_id == account_id => {
                previous
            }
            _ => StartReview {
                request_id: uuid::Uuid::new_v4().to_string(),
                url: self.url.clone(),
                backend,
                account_id,
                model: None,
            },
        };
        self.starting = true;
        self.menu_open = false;
        self.notice = None;
        let mut params = serde_json::to_value(&request).unwrap_or_default();
        params["targetDeviceId"] = self.params()["targetDeviceId"].clone();
        self.action = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::START_CODE_REVIEW, params)
                .await;
            let _ = this.update(cx, |page, cx| {
                page.starting = false;
                match result {
                    Ok(value) => {
                        if let Ok(run) = serde_json::from_value::<ReviewRun>(value) {
                            page.last_seen = Some((run.id.clone(), run.stage));
                            page.runs.retain(|r| r.id != run.id);
                            page.runs.insert(0, run);
                        }
                    }
                    Err(e) => {
                        page.unconfirmed = Some(request);
                        page.notice = Some(format!("Couldn't start the review: {e}"));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        let (Some(engine), Some(run)) = (
            self.state.read(cx).engine().cloned(),
            self.latest().map(|r| r.id.clone()),
        ) else {
            return;
        };
        self.menu_open = false;
        let mut params = self.params();
        params["runId"] = run.into();
        self.action = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::CANCEL_CODE_REVIEW, params)
                .await;
            let _ = this.update(cx, |page, cx| {
                match result {
                    Ok(value) => {
                        if let Ok(run) = serde_json::from_value::<ReviewRun>(value["run"].clone())
                            && let Some(slot) = page.runs.iter_mut().find(|r| r.id == run.id)
                        {
                            *slot = run;
                        }
                    }
                    Err(e) => page.notice = Some(format!("Couldn't cancel the review: {e}")),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for PullRequestReview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let running = self.running();
        let latest = self.latest().cloned();
        let review_url = latest.as_ref().and_then(|r| r.review_url.clone());
        let choice = self.choice();
        let disabled = self.starting || running || self.installed != Some(true);
        let error = self
            .notice
            .clone()
            .or_else(|| {
                latest
                    .as_ref()
                    .filter(|r| !r.stage.active())
                    .and_then(|r| r.error.clone())
            })
            .or_else(|| {
                (self.installed == Some(false))
                    .then(|| self.setup_message.clone())
                    .flatten()
            });

        let header = div()
            .flex()
            .items_center()
            .child(
                div()
                    .id("pr-review-toggle")
                    .debug_selector(|| "pr-review-toggle".into())
                    .role(gpui::Role::Button)
                    .tab_index(0)
                    .aria_label("Zuse Review")
                    .aria_expanded(self.open)
                    .h(px(26.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(crate::typography::text_sm())
                    .text_color(theme.text_muted)
                    .cursor_pointer()
                    .hover(|style| style.text_color(theme.text))
                    .child("Zuse Review")
                    .child(
                        crate::icons::icon(if self.open {
                            crate::icons::ALT_ARROW_DOWN
                        } else {
                            crate::icons::ALT_ARROW_RIGHT
                        })
                        .size(px(12.0))
                        .flex_none()
                        .text_color(theme.text_muted),
                    )
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.open = !page.open;
                        cx.notify();
                    })),
            )
            .child(div().flex_1())
            .children(review_url.clone().map(|url| {
                div()
                    .id("pr-review-open")
                    .role(gpui::Role::Link)
                    .tab_index(0)
                    .aria_label("Open review on GitHub")
                    .size(px(24.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.glass_hover()))
                    .child(
                        crate::icons::icon(crate::icons::ARROW_UP_RIGHT)
                            .size(px(13.0))
                            .text_color(theme.text_muted),
                    )
                    .on_click(move |_, _, cx| cx.open_url(&url))
            }));
        if !self.open {
            return div()
                .id("pr-zuse-review")
                .pt(px(16.0))
                .flex()
                .flex_col()
                .child(header);
        }

        let log = (running && latest.as_ref().is_some_and(|r| !r.activity.is_empty())).then(|| {
            let lines = latest
                .as_ref()
                .map(|r| r.activity.clone())
                .unwrap_or_default();
            let last = lines.len().saturating_sub(1);
            div()
                .id("pr-review-log")
                .mx(px(8.0))
                .px(px(14.0))
                .py(px(12.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .border_1()
                .border_color(theme.border)
                .rounded(px(8.0))
                .text_size(crate::typography::text_xs())
                .children(lines.into_iter().enumerate().map(|(i, line)| {
                    div()
                        .truncate()
                        .text_color(if i == last {
                            theme.text
                        } else {
                            theme.text_faint
                        })
                        .child(line)
                }))
        });

        let stale = self.head.is_some()
            && latest
                .as_ref()
                .is_some_and(|r| r.head.is_some() && r.head != self.head);
        let result = (!running && !self.findings.is_empty()).then(|| {
            let open = self
                .findings
                .iter()
                .filter(|f| !self.resolved.contains(&f.id))
                .count();
            let title = headline(latest.as_ref().and_then(|r| r.summary.as_deref()));
            let mut rows = div()
                .id("pr-review-findings")
                .role(gpui::Role::List)
                .aria_label("Review findings")
                .flex()
                .flex_col();
            for (ix, row) in self.findings.iter().enumerate() {
                let resolved = self.resolved.contains(&row.id);
                let tint = match row.severity.as_str() {
                    "Critical" | "High" => theme.danger,
                    "Medium" => theme.warning,
                    _ => theme.text_muted,
                };
                let (path, start, end) = (row.path.clone(), row.line, row.end);
                rows = rows.child(
                    div()
                        .id(("pr-review-finding", ix))
                        .debug_selector(move || format!("pr-review-finding-{ix}"))
                        .role(gpui::Role::ListItem)
                        .tab_index(0)
                        .aria_label(SharedString::from(format!(
                            "{} {}",
                            row.severity, row.title
                        )))
                        .px(px(8.0))
                        .py(px(6.0))
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .when(resolved, |el| el.opacity(0.55))
                        .hover(|style| style.bg(theme.glass_hover()))
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap(px(6.0))
                                .min_w_0()
                                .text_size(crate::typography::text_sm())
                                .child(
                                    div()
                                        .flex_none()
                                        .text_color(tint)
                                        .child(row.severity.clone()),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_color(theme.text)
                                        .child(row.title.clone()),
                                ),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(crate::typography::text_xs())
                                .text_color(theme.text_faint)
                                .child(row.lines.clone()),
                        )
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(OpenFinding {
                                path: path.clone(),
                                start,
                                end,
                            })
                        })),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .px(px(8.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(crate::typography::text_sm())
                                .text_color(theme.text)
                                .child(if title.is_empty() {
                                    status_line(latest.as_ref(), self.head.as_deref())
                                } else {
                                    title
                                }),
                        )
                        .child(
                            div()
                                .text_size(crate::typography::text_xs())
                                .text_color(theme.text_faint)
                                .child(format!(
                                    "{}{}",
                                    if open > 0 {
                                        format!("{open} open")
                                    } else {
                                        "All resolved".into()
                                    },
                                    if stale {
                                        " · new commits since this review"
                                    } else {
                                        ""
                                    }
                                )),
                        ),
                )
                .child(rows)
        });
        let label = if running {
            "Reviewing"
        } else if self.starting {
            "Starting"
        } else if latest.is_some() {
            "Review again"
        } else {
            "Review"
        };
        let go = div()
            .id("pr-review-go")
            .debug_selector(|| "pr-review-go".into())
            .role(gpui::Role::Button)
            .tab_index(0)
            .aria_label(label)
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .text_size(crate::typography::text_sm())
            .text_color(if disabled {
                theme.text_muted
            } else {
                theme.text
            })
            .child(if running || self.starting {
                crate::loaders::mini_mono_spinner(
                    "pr-review-spinner",
                    1.5,
                    theme.text_muted,
                    cx.entity_id(),
                    cx,
                )
                .into_any_element()
            } else {
                crate::icons::icon(crate::icons::ZUSE_LOGO)
                    .size(px(14.0))
                    .text_color(theme.text)
                    .into_any_element()
            })
            .child(label)
            .when(!disabled, |el| {
                el.cursor_pointer()
                    .hover(|style| style.bg(theme.glass_hover()))
                    .on_click(cx.listener(|page, _, _, cx| page.start(cx)))
            });
        let more = div()
            .id("pr-review-more")
            .debug_selector(|| "pr-review-more".into())
            .role(gpui::Role::Button)
            .tab_index(0)
            .aria_label("Review options")
            .aria_expanded(self.menu_open)
            .w(px(36.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .border_l_1()
            .border_color(theme.border)
            .cursor_pointer()
            .hover(|style| style.bg(theme.glass_hover()))
            .when(self.menu_open, |el| el.bg(theme.glass_hover()))
            .child(
                crate::icons::icon(crate::icons::ALT_ARROW_DOWN)
                    .size(px(12.0))
                    .text_color(theme.text_muted),
            )
            .on_click(cx.listener(|page, _, _, cx| {
                page.menu_open = !page.menu_open;
                cx.notify();
            }));
        let button = div()
            .mx(px(8.0))
            .h(px(36.0))
            .flex()
            .border_1()
            .border_color(theme.border)
            .rounded(px(8.0))
            .bg(theme.glass())
            .overflow_hidden()
            .child(go)
            .child(more);

        let menu = self.menu_open.then(|| {
            let row = |id: SharedString, icon: &'static str, text: String, tint| {
                div()
                    .id(id)
                    .role(gpui::Role::MenuItem)
                    .tab_index(0)
                    .h(px(28.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .rounded(px(6.0))
                    .text_size(crate::typography::text_sm())
                    .text_color(tint)
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.glass_hover()))
                    .child(crate::icons::icon(icon).size(px(14.0)).text_color(tint))
                    .child(div().truncate().child(text))
            };
            let mut list = div()
                .id("pr-review-menu")
                .mx(px(8.0))
                .p(px(4.0))
                .flex()
                .flex_col()
                .border_1()
                .border_color(theme.border)
                .rounded(px(8.0));
            for option in self.options() {
                let icon = if self.is_picked(&option) {
                    crate::icons::CHECK
                } else if option.0 == ReviewBackend::Codex {
                    crate::icons::CODEX_MARK
                } else {
                    crate::icons::CLAUDE_MARK
                };
                let text = format!(
                    "{} · {}",
                    backend_name(option.0),
                    self.account_name(&option)
                );
                let id = SharedString::from(format!(
                    "pr-review-option-{}-{}",
                    option.0.as_str(),
                    option.1.as_deref().unwrap_or("device")
                ));
                list = list.child(row(id, icon, text, theme.text).on_click(cx.listener(
                    move |page, _, _, cx| {
                        page.picked = Some(option.clone());
                        page.menu_open = false;
                        cx.notify();
                    },
                )));
            }
            if let Some(url) = review_url.clone() {
                list = list.child(
                    row(
                        "pr-review-menu-open".into(),
                        crate::icons::ARROW_UP_RIGHT,
                        "Open review on GitHub".into(),
                        theme.text,
                    )
                    .on_click(move |_, _, cx| cx.open_url(&url)),
                );
            }
            if running {
                list = list.child(
                    row(
                        "pr-review-cancel".into(),
                        crate::icons::STOP,
                        "Cancel review".into(),
                        theme.danger,
                    )
                    .on_click(cx.listener(|page, _, _, cx| page.cancel(cx))),
                );
            }
            list
        });

        div()
            .id("pr-zuse-review")
            .pt(px(16.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(header)
            .when(result.is_none(), |el| {
                el.child(
                    div()
                        .px(px(8.0))
                        .text_size(crate::typography::text_sm())
                        .text_color(theme.text_muted)
                        .child(status_line(latest.as_ref(), self.head.as_deref())),
                )
            })
            .children(result)
            .children(log)
            .child(button)
            .children(menu)
            .child(
                div()
                    .flex()
                    .justify_center()
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_faint)
                    .child(format!(
                        "{} · {}",
                        backend_name(choice.0),
                        self.account_name(&choice)
                    )),
            )
            .children(error.map(|text| {
                div()
                    .px(px(8.0))
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.danger)
                    .child(text)
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(stage: ReviewStage) -> ReviewRun {
        ReviewRun {
            id: "r".into(),
            request: StartReview {
                request_id: "r".into(),
                url: "https://github.com/o/r/pull/1".into(),
                backend: ReviewBackend::Codex,
                account_id: None,
                model: None,
            },
            stage,
            created_at: 0,
            updated_at: 0,
            head: Some("a".into()),
            summary: None,
            findings: 0,
            error: None,
            activity: vec![],
            review_url: None,
        }
    }
    #[test]
    fn findings_are_listed_worst_first_and_resolved_by_marker() {
        let report = json!({"findings":[
            {"id":"f1","candidate":{"title":"Minor","severity":"low","location":{"path":"src/a.rs","start_line":3,"end_line":3}}},
            {"id":"f2","candidate":{"title":"Drops messages","severity":"medium","location":{"path":"crates/ui/src/history.rs","start_line":155,"end_line":160}}}
        ]});
        let rows = finding_rows(&report);
        assert_eq!(rows[0].title, "Drops messages");
        assert_eq!(rows[0].severity, "Medium");
        assert_eq!(rows[0].lines, "history.rs · Lines 155-160");
        assert_eq!(rows[0].line, 155);
        assert_eq!(rows[1].lines, "a.rs · Line 3");
        let thread = zuse_protocol::ChangeRequestReviewThread {
            is_resolved: true,
            comments: vec![zuse_protocol::ChangeRequestComment {
                body: "### Drops messages\n\n<!-- zuse-finding:f2 -->".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(
            resolved_findings(&[thread]),
            ["f2".to_owned()]
                .into_iter()
                .collect::<std::collections::HashSet<_>>()
        );
        assert_eq!(
            headline(Some(
                "Refusal recovery can hide messages.  More detail here."
            )),
            "Refusal recovery can hide messages."
        );
    }
    #[test]
    fn status_line_matches_the_web_section() {
        assert_eq!(status_line(None, None), "Not reviewed yet");
        let mut done = run(ReviewStage::Complete);
        assert_eq!(status_line(Some(&done), Some("a")), "No issues found");
        done.findings = 2;
        done.review_url = Some("https://github.com/x".into());
        assert_eq!(
            status_line(Some(&done), Some("a")),
            "2 issues found · posted to GitHub"
        );
        assert_eq!(
            status_line(Some(&done), Some("b")),
            "New commits since the last review"
        );
        assert_eq!(
            status_line(Some(&run(ReviewStage::Posting)), None),
            "Posting the review to GitHub"
        );
    }
}
