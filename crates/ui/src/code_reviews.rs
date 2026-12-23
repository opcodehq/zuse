//! Zuse Review inside the pull request pane: one button, live progress while it runs, and
//! the result posted to GitHub as a pull request review (it then shows in Feedback and the
//! checks list). The engine decides the findings (GetCodeReview); this module only renders
//! them, like apps/web-solid/src/features/reviews/PullRequestReview.tsx.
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
    /// Which version of the file the lines are in: the diff highlights them on that side.
    pub side: FindingSide,
}

/// Where a finding points, shown under its title: "retry.ts · Lines 2-3".
pub(crate) fn finding_location(finding: &ReviewFinding) -> String {
    let name = finding.path.rsplit('/').next().unwrap_or(&finding.path);
    let (start, end) = (finding.start_line, finding.end_line);
    let lines = if start == end {
        format!("{name} · Line {start}")
    } else {
        format!("{name} · Lines {start}-{end}")
    };
    if finding.posted {
        lines
    } else {
        format!("{lines} · not posted")
    }
}

/// "N open" or "All resolved" over the findings posted to GitHub (only those have a thread);
/// `None` when none was posted.
pub(crate) fn open_line(
    findings: &[ReviewFinding],
    resolved: &std::collections::HashSet<String>,
) -> Option<String> {
    let mut posted = findings.iter().filter(|f| f.posted).peekable();
    posted.peek()?;
    let open = posted.filter(|f| !resolved.contains(&f.id)).count();
    Some(if open > 0 {
        format!("{open} open")
    } else {
        "All resolved".into()
    })
}

type Choice = (ReviewBackend, Option<String>);

pub struct PullRequestReview {
    state: Entity<AppState>,
    url: String,
    device: Option<String>,
    pub(crate) head: Option<String>,
    /// Findings resolved on GitHub; the pane sets this from the PR's review threads.
    pub(crate) resolved: std::collections::HashSet<String>,
    findings: Vec<ReviewFinding>,
    headline: String,
    findings_for: Option<String>,
    open: bool,
    menu_open: bool,
    picked: Option<Choice>,
    accounts: Vec<AgentAccount>,
    runs: Vec<ReviewRun>,
    auto: AutoReviewStatus,
    installed: Option<bool>,
    setup_message: Option<String>,
    starting: bool,
    notice: Option<String>,
    /// A start whose reply was lost; retrying reuses its ID so it can't run twice.
    unconfirmed: Option<StartReview>,
    last_seen: Option<(String, ReviewStage)>,
    /// Pane reads asked for because a run read a newer commit than the pane shows, per run.
    caught_up: (String, u8),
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
pub(crate) fn status_line(
    run: Option<&ReviewRun>,
    head: Option<&str>,
    auto: &AutoReviewStatus,
) -> String {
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
            if outdated(run, head) {
                return "New commits since the last review".into();
            }
            if auto.phase == AutoReviewPhase::Resolved && run.findings == 0 {
                return format!("All findings fixed in {}", rounds(auto.round));
            }
            let found = if run.unresolved > 0 {
                format!("{} inline · {} unverified", run.findings, run.unresolved)
            } else if run.findings == 0 {
                "No inline findings".to_owned()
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

/// Whether the pull request has moved on from the commit `run` read.
fn outdated(run: &ReviewRun, head: Option<&str>) -> bool {
    head.is_some() && run.head.is_some() && run.head.as_deref() != head
}

fn rounds(n: usize) -> String {
    format!("{n} round{}", if n == 1 { "" } else { "s" })
}

/// What automatic review adds to the status line, after a dot; `None` when it
/// has nothing to add.
pub(crate) fn auto_line(
    auto: &AutoReviewStatus,
    run: Option<&ReviewRun>,
    head: Option<&str>,
) -> Option<String> {
    if let Some(run) = run.filter(|r| r.stage.active()) {
        return run.automatic.then(|| "started automatically".into());
    }
    // How the last findings ended says nothing about newer commits.
    if auto.phase != AutoReviewPhase::Fixing && run.is_some_and(|run| outdated(run, head)) {
        return None;
    }
    match auto.phase {
        AutoReviewPhase::Fixing => Some(format!(
            "fixing, round {} of {}",
            auto.round, auto.max_rounds
        )),
        AutoReviewPhase::NotFixed => Some("the chat pushed no fix".into()),
        AutoReviewPhase::Stopped => Some(format!("stopped after {} of fixes", rounds(auto.round))),
        // With nothing found, the status line itself says so.
        AutoReviewPhase::Resolved => run
            .is_some_and(|run| run.findings > 0)
            .then(|| format!("fixed in {}", rounds(auto.round))),
        AutoReviewPhase::Idle | AutoReviewPhase::Waiting | AutoReviewPhase::Skipped => None,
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
            headline: String::new(),
            findings_for: None,
            open: true,
            menu_open: false,
            picked: None,
            accounts: vec![],
            runs: vec![],
            auto: Default::default(),
            installed: None,
            setup_message: None,
            starting: false,
            notice: None,
            unconfirmed: None,
            last_seen: None,
            caught_up: Default::default(),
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
        self.installed = None;
        let params = self.params();
        let executor = cx.background_executor().clone();
        self.poll = Some(cx.spawn(async move |this, cx| {
            // The PR pane can mount before the device engine connects.
            let engine = loop {
                match this.update(cx, |page, cx| page.state.read(cx).engine().cloned()) {
                    Ok(Some(engine)) => break engine,
                    Ok(None) => executor.timer(std::time::Duration::from_secs(1)).await,
                    Err(_) => return,
                }
            };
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
                            Some("Couldn't check Zuse Review. Check the device connection.".into());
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
                    let mut target = params.clone();
                    let _ = this.update(cx, |page, _| target["url"] = page.url.clone().into());
                    // An older device has no automatic review.
                    let auto = engine
                        .client()
                        .call(methods::GET_AUTO_REVIEW, target)
                        .await
                        .ok()
                        .and_then(|value| serde_json::from_value(value).ok())
                        .unwrap_or_default();
                    let _ = this.update(cx, |page, cx| {
                        page.auto = auto;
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
        let finished = self
            .latest()
            .filter(|r| r.stage == ReviewStage::Complete)
            .cloned();
        let landed = self.last_seen.is_some()
            && seen != self.last_seen
            && finished.as_ref().is_some_and(|r| r.review_url.is_some());
        // A review can finish on a commit the pane hasn't read yet, and a read
        // just after a push can still be the old one.
        let behind = finished
            .filter(|run| outdated(run, self.head.as_deref()))
            .is_some_and(|run| {
                if self.caught_up.0 != run.id {
                    self.caught_up = (run.id, 0);
                }
                self.caught_up.1 += 1;
                self.caught_up.1 <= 3
            });
        if landed || behind {
            cx.emit(ReviewPosted);
        }
        self.last_seen = seen;
        self.load_findings(cx);
    }

    /// A finished run's findings come from its local report on the device.
    fn load_findings(&mut self, cx: &mut Context<Self>) {
        let Some(run) = self
            .latest()
            .filter(|r| r.stage == ReviewStage::Complete)
            .map(|r| r.id.clone())
        else {
            self.findings.clear();
            self.headline.clear();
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
                match result.map(serde_json::from_value::<ReviewDetail>) {
                    Ok(Ok(detail)) => {
                        page.findings = detail.findings;
                        page.headline = detail.headline;
                    }
                    // Try again on the next poll.
                    _ => page.findings_for = None,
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
        let choice = match latest.as_ref().filter(|r| r.stage.active()) {
            Some(run) => (run.request.backend, run.request.account_id.clone()),
            None => self.choice(),
        };
        let disabled = self.starting || self.installed.is_none();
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

        // Why an automatic review or fix is waiting; a plain note, not an error.
        let note = self
            .auto
            .reason
            .clone()
            .filter(|_| !running && error.is_none());
        let suffix = auto_line(&self.auto, latest.as_ref(), self.head.as_deref())
            .map(|text| format!(" · {text}"))
            .unwrap_or_default();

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
            .children(latest.as_ref().filter(|r| r.stage.active()).map(|run| {
                let now = chrono::Utc::now().timestamp_millis();
                let seconds = now.saturating_sub(run.created_at).max(0) / 1000;
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(8.0))
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child(crate::loaders::mini_mono_spinner(
                        "pr-review-live",
                        2.0,
                        theme.text,
                        cx.entity_id(),
                        cx,
                    ))
                    .child(format!("{}:{:02}", seconds / 60, seconds % 60))
            }))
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
                .pl(px(10.0))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .border_l_1()
                .border_color(theme.border)
                .text_size(crate::typography::text_xs())
                .children(
                    lines
                        .into_iter()
                        .enumerate()
                        .skip(last.saturating_sub(2))
                        .map(|(i, line)| {
                            div()
                                .truncate()
                                .text_color(if i == last {
                                    theme.text
                                } else {
                                    theme.text_faint
                                })
                                .child(line)
                        }),
                )
        });

        let stale = self.head.is_some()
            && latest
                .as_ref()
                .is_some_and(|r| r.head.is_some() && r.head != self.head);
        let result = (!running && !self.findings.is_empty()).then(|| {
            let progress = open_line(&self.findings, &self.resolved)
                .unwrap_or_else(|| status_line(latest.as_ref(), self.head.as_deref(), &self.auto));
            let title = self.headline.clone();
            let mut rows = div()
                .id("pr-review-findings")
                .role(gpui::Role::List)
                .aria_label("Review findings")
                .flex()
                .flex_col();
            for (ix, row) in self.findings.iter().enumerate() {
                // Unposted findings have no thread: never resolved, shown quieter.
                let quiet = !row.posted || self.resolved.contains(&row.id);
                let severity = row.severity.label();
                let tint = match row.severity {
                    FindingSeverity::Critical | FindingSeverity::High => theme.danger,
                    FindingSeverity::Medium => theme.warning,
                    FindingSeverity::Low => theme.text_muted,
                };
                let (path, start, end, side) =
                    (row.path.clone(), row.start_line, row.end_line, row.side);
                rows = rows.child(
                    div()
                        .id(("pr-review-finding", ix))
                        .debug_selector(move || format!("pr-review-finding-{ix}"))
                        .role(gpui::Role::ListItem)
                        .tab_index(0)
                        .aria_label(SharedString::from(format!("{severity} {}", row.title)))
                        .px(px(8.0))
                        .py(px(6.0))
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .when(quiet, |el| el.opacity(0.55))
                        .hover(|style| style.bg(theme.glass_hover()))
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap(px(6.0))
                                .min_w_0()
                                .text_size(crate::typography::text_sm())
                                .child(div().flex_none().text_color(tint).child(severity))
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
                                .child(finding_location(row)),
                        )
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(OpenFinding {
                                path: path.clone(),
                                start,
                                end,
                                side,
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
                                    status_line(latest.as_ref(), self.head.as_deref(), &self.auto)
                                } else {
                                    title
                                }),
                        )
                        .child(
                            div()
                                .text_size(crate::typography::text_xs())
                                .text_color(theme.text_faint)
                                .child(format!(
                                    "{progress}{suffix}{}",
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
        let label = if self.starting {
            "Starting"
        } else if self.installed.is_none() {
            if self.state.read(cx).engine().is_none() {
                "Waiting for connection"
            } else {
                "Checking Zuse Review"
            }
        } else if self.installed == Some(false) {
            "Retry setup"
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
            .child(if disabled {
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
                    .on_click(cx.listener(|page, _, _, cx| {
                        if page.installed == Some(false) {
                            page.refresh_loop(cx);
                            cx.notify();
                        } else {
                            page.start(cx);
                        }
                    }))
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

        let menu = (self.menu_open && !running).then(|| {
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
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .text_color(if running {
                            theme.text
                        } else {
                            theme.text_muted
                        })
                        .child(div().flex_1().min_w_0().truncate().child(format!(
                            "{}{suffix}",
                            status_line(latest.as_ref(), self.head.as_deref(), &self.auto)
                        )))
                        .when(running, |row| {
                            row.child(
                                div()
                                    .id("pr-review-cancel")
                                    .role(gpui::Role::Button)
                                    .tab_index(0)
                                    .aria_label("Cancel review")
                                    .cursor_pointer()
                                    .flex_none()
                                    .text_size(crate::typography::text_xs())
                                    .text_color(theme.text_muted)
                                    .px(px(8.0))
                                    .py(px(4.0))
                                    .rounded(px(6.0))
                                    .bg(theme.glass())
                                    .hover(|s| s.bg(theme.glass_hover()).text_color(theme.danger))
                                    .child("Cancel")
                                    .on_click(cx.listener(|page, _, _, cx| page.cancel(cx))),
                            )
                        }),
                )
            })
            .children(result)
            .children(log)
            .when(!running, |el| el.child(button))
            .children(menu)
            .child(
                div()
                    .flex()
                    .when(!running, |el| el.justify_center())
                    .px(px(8.0))
                    .truncate()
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
            .children(note.map(|text| {
                div()
                    .px(px(8.0))
                    .text_center()
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_faint)
                    .child(text)
            }))
    }
}
