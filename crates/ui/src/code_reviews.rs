//! Native review inbox. Uses the same device-owned run API as the web app.
use crate::{composer::ComposerInput, state::AppState, theme::Theme};
use gpui::{Action, Context, Entity, IntoElement, Render, Task, Window, div, prelude::*, px};
use serde_json::{Value, json};
use zuse_protocol::{AgentAccount, code_review::*};
use zuse_rpc::methods;

#[derive(Clone, PartialEq, Action)]
#[action(namespace=shell,no_json)]
pub struct OpenCodeReviews {
    pub url: Option<String>,
    pub device: Option<String>,
}

pub struct CodeReviewsPage {
    state: Entity<AppState>,
    input: Entity<ComposerInput>,
    device: Option<String>,
    backend: ReviewBackend,
    account: Option<String>,
    accounts: Vec<AgentAccount>,
    runs: Vec<ReviewRun>,
    selected: Option<String>,
    report: Option<Value>,
    notice: Option<String>,
    pending: Option<StartReview>,
    busy: bool,
    installed: bool,
    remove_pending: Option<String>,
    report_version: Option<(String, i64)>,
    poll: Option<Task<()>>,
    action: Option<Task<()>>,
}
impl CodeReviewsPage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            ComposerInput::with_context(
                "https://github.com/owner/repository/pull/123",
                "PaletteSearch",
                cx,
            )
            .with_single_line()
            .with_tab_stop()
        });
        let mut page = Self {
            state,
            input,
            device: None,
            backend: ReviewBackend::Codex,
            account: None,
            accounts: vec![],
            runs: vec![],
            selected: None,
            report: None,
            notice: None,
            pending: None,
            busy: false,
            installed: false,
            remove_pending: None,
            report_version: None,
            poll: None,
            action: None,
        };
        page.refresh_loop(cx);
        page
    }
    pub fn open(&mut self, url: Option<String>, device: Option<String>, cx: &mut Context<Self>) {
        if let Some(url) = url {
            self.input.update(cx, |input, cx| input.set_text(url, cx));
        }
        self.action = None;
        self.installed = false;
        self.report_version = None;
        self.device = device;
        self.runs.clear();
        self.accounts.clear();
        self.selected = None;
        self.report = None;
        self.account = None;
        self.pending = None;
        self.busy = false;
        self.refresh_loop(cx);
        cx.notify();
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
            let setup=engine.client().call(methods::GET_CODE_REVIEW_SETUP,params.clone()).await;
            let _=this.update(cx,|page,cx|{page.installed=setup.as_ref().is_ok_and(|v|v["installed"]==true);if !page.installed {page.notice=Some("Install the private Zuse Review component on this runner, or choose another device. Update Zuse if the runner does not support reviews.".into());}cx.notify();});
            let accounts = engine
                .client()
                .call(methods::LIST_AGENT_ACCOUNTS, params.clone())
                .await;
            let _ = this.update(cx, |page, cx| {
                if let Ok(value) = accounts {
                    page.accounts =
                        serde_json::from_value(value["accounts"].clone()).unwrap_or_default();
                }
                cx.notify();
            });
            loop {
                let rows = engine
                    .client()
                    .call(methods::LIST_CODE_REVIEWS, params.clone())
                    .await;
                let selected = this.update(cx, |page, cx| {
                    match rows {
                        Ok(value) => {
                            page.runs = serde_json::from_value(value).unwrap_or_default();
                            if let Some(id) = page.pending.as_ref().map(|p| p.request_id.clone())
                                && page.runs.iter().any(|r| r.id == id)
                            {
                                page.selected = Some(id);
                                page.pending = None;
                            }
                        }
                        Err(e) => page.notice = Some(format!("Couldn't load reviews: {e}")),
                    }
                    cx.notify();
                    page.selected
                        .as_ref()
                        .and_then(|id| page.runs.iter().find(|r| &r.id == id))
                        .filter(|r|page.report_version.as_ref()!=Some(&(r.id.clone(),r.updated_at)))
                        .map(|r| (r.id.clone(), r.updated_at))
                });
                if let Ok(Some((id, version))) = selected {
                    let mut detail = params.clone();
                    detail["runId"] = id.clone().into();
                    if let Ok(value) = engine.client().call(methods::GET_CODE_REVIEW, detail).await
                    {
                        let _ = this.update(cx, |page, cx| {
                            if page.selected.as_ref() == Some(&id)
                                && page
                                    .runs
                                    .iter()
                                    .any(|r| r.id == id && r.updated_at == version)
                            {
                                page.report_version=Some((id.clone(),version));
                                page.report = value.get("report").filter(|v| !v.is_null()).cloned();
                                cx.notify();
                            }
                        });
                    }
                }
                executor.timer(std::time::Duration::from_secs(2)).await;
                if this.upgrade().is_none() {
                    break;
                }
            }
        }));
    }
    fn start(&mut self, previous: Option<StartReview>, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if !self.installed {
            self.notice = Some(
                "This runner needs the private Zuse Review component before it can run reviews."
                    .into(),
            );
            cx.notify();
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let mut request = previous.unwrap_or_else(|| StartReview {
            request_id: uuid::Uuid::new_v4().to_string(),
            url: self.input.read(cx).text().trim().to_owned(),
            backend: self.backend,
            account_id: self.account.clone(),
            model: None,
        });
        if request.url.is_empty() {
            self.notice = Some("Enter a GitHub pull request URL.".into());
            cx.notify();
            return;
        }
        if let Some(pending) = &self.pending
            && pending.url == request.url
            && pending.backend == request.backend
            && pending.account_id == request.account_id
        {
            request.request_id = pending.request_id.clone();
        }
        self.pending = Some(request.clone());
        self.busy = true;
        self.notice = None;
        let mut params = serde_json::to_value(request).unwrap();
        params["targetDeviceId"] = self.params()["targetDeviceId"].clone();
        self.action=Some(cx.spawn(async move|this,cx|{
            let result=engine.client().call(methods::START_CODE_REVIEW,params).await;
            let _=this.update(cx,|page,cx|{page.busy=false;match result {Ok(value)=>if let Ok(run)=serde_json::from_value::<ReviewRun>(value){page.selected=Some(run.id.clone());page.runs.retain(|r|r.id!=run.id);page.runs.insert(0,run);page.report=None;page.pending=None;},Err(e)=>page.notice=Some(format!("Couldn't confirm review: {e}. Refresh history before retrying; this request keeps the same ID."))}cx.notify();});
        }));
        cx.notify();
    }
    fn mutate(
        &mut self,
        method: &'static str,
        id: String,
        finding: Option<(String, ReviewDisposition)>,
        cx: &mut Context<Self>,
    ) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let affected = id.clone();
        let mut params = self.params();
        params["runId"] = id.into();
        if let Some((id, d)) = finding {
            params["findingId"] = id.into();
            params["disposition"] = serde_json::to_value(d).unwrap();
        }
        self.action = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(method, params).await;
            let _ = this.update(cx, |page, cx| {
                match result {
                    Err(e) => page.notice = Some(e.to_string()),
                    Ok(_) if method == methods::DELETE_CODE_REVIEW => {
                        page.runs.retain(|r| r.id != affected);
                        if page.selected.as_ref() == Some(&affected) {
                            page.selected = None;
                            page.report = None;
                            page.report_version = None;
                        }
                        page.remove_pending = None;
                    }
                    _ => {}
                }
                cx.notify();
            });
        }));
    }
}
fn button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let label = label.into();
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .px(px(10.))
        .py(px(7.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border)
        .cursor_pointer()
        .text_size(px(12.))
        .child(label)
}
impl Render for CodeReviewsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let backend = self.backend;
        let mut runners = div().flex().flex_wrap().gap(px(6.)).mb(px(12.)).child(
            div()
                .py(px(7.))
                .text_size(px(12.))
                .text_color(theme.text_muted)
                .child("Runner"),
        );
        let local = self.state.read(cx).local_device_id.clone();
        for device in self.state.read(cx).devices.clone() {
            let target = if Some(&device.id) == local.as_ref() {
                None
            } else {
                Some(device.id.clone())
            };
            let selected = self.device == target;
            runners = runners.child(
                button(
                    gpui::SharedString::from(format!("review-runner-{}", device.id)),
                    device.name,
                    &theme,
                )
                .when(selected, |v| v.bg(theme.bg_selected))
                .on_click(cx.listener(move |page, _, _, cx| page.open(None, target.clone(), cx))),
            );
        }
        let mut accounts = div().flex().flex_wrap().gap(px(6.)).child(
            button("review-device-account", "Device login", &theme)
                .when(self.account.is_none(), |v| v.bg(theme.bg_selected))
                .on_click(cx.listener(|p, _, _, cx| {
                    p.account = None;
                    cx.notify();
                })),
        );
        for a in self.accounts.iter().filter(|a| {
            a.harness
                == if backend == ReviewBackend::Codex {
                    zuse_protocol::HarnessId::Codex
                } else {
                    zuse_protocol::HarnessId::ClaudeCode
                }
                && a.auth_kind != Some(zuse_protocol::AgentAuthKind::ApiKey)
                && (a.switchable || a.active)
        }) {
            let id = a.id.clone();
            accounts = accounts.child(
                button(
                    gpui::SharedString::from(format!("review-account-{id}")),
                    a.email
                        .clone()
                        .or(a.display_name.clone())
                        .unwrap_or_else(|| id.clone()),
                    &theme,
                )
                .when(self.account.as_ref() == Some(&id), |v| {
                    v.bg(theme.bg_selected)
                })
                .on_click(cx.listener(move |p, _, _, cx| {
                    p.account = Some(id.clone());
                    cx.notify();
                })),
            );
        }
        let mut history = div()
            .w(px(250.))
            .flex_none()
            .pr(px(16.))
            .border_r_1()
            .border_color(theme.border)
            .child(div().text_size(px(12.)).mb(px(12.)).child("Review history"));
        for run in &self.runs {
            let id = run.id.clone();
            history = history.child(
                div()
                    .id(gpui::SharedString::from(format!("review-history-{id}")))
                    .p(px(12.))
                    .mb(px(4.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .when(self.selected.as_ref() == Some(&id), |v| {
                        v.bg(theme.bg_selected)
                    })
                    .child(
                        div().text_size(px(12.)).child(
                            run.request
                                .url
                                .trim_start_matches("https://github.com/")
                                .to_owned(),
                        ),
                    )
                    .child(
                        div()
                            .mt(px(5.))
                            .text_size(px(11.))
                            .text_color(theme.text_muted)
                            .child(format!("{:?} · {} findings", run.stage, run.findings)),
                    )
                    .on_click(cx.listener(move |p, _, _, cx| {
                        p.selected = Some(id.clone());
                        p.report = None;
                        p.report_version = None;
                        cx.notify();
                    })),
            );
        }
        if self.runs.is_empty() {
            history = history.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.text_muted)
                    .child("Your reviews appear here."),
            );
        }
        let mut detail = div().flex_1().min_w_0().pl(px(24.));
        let selected = self
            .selected
            .as_ref()
            .and_then(|id| self.runs.iter().find(|r| &r.id == id))
            .cloned();
        if let Some(run) = selected {
            detail = detail.child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(div().text_size(px(18.)).child(format!("{:?}", run.stage)))
                    .child(if run.stage.active() {
                        let id = run.id.clone();
                        button("review-cancel", "Cancel review", &theme)
                            .on_click(cx.listener(move |p, _, _, cx| {
                                p.mutate(methods::CANCEL_CODE_REVIEW, id.clone(), None, cx)
                            }))
                            .into_any_element()
                    } else {
                        let mut request = run.request.clone();
                        request.request_id = uuid::Uuid::new_v4().to_string();
                        button("review-rerun", "Review latest head", &theme)
                            .on_click(
                                cx.listener(move |p, _, _, cx| p.start(Some(request.clone()), cx)),
                            )
                            .into_any_element()
                    }),
            );
            if !run.stage.active() {
                let id = run.id.clone();
                let confirm = self.remove_pending.as_ref() == Some(&id);
                detail = detail.child(
                    button(
                        "review-remove",
                        if confirm {
                            "Confirm removal"
                        } else {
                            "Remove from history"
                        },
                        &theme,
                    )
                    .on_click(cx.listener(move |page, _, _, cx| {
                        if page.remove_pending.as_ref() == Some(&id) {
                            page.mutate(methods::DELETE_CODE_REVIEW, id.clone(), None, cx);
                        } else {
                            page.remove_pending = Some(id.clone());
                            cx.notify();
                        }
                    })),
                );
            }
            if let Some(error) = &run.error {
                detail = detail.child(
                    div()
                        .my(px(12.))
                        .text_color(theme.text_muted)
                        .child(error.clone()),
                );
            }
            if let Some(report) = &self.report {
                detail =
                    detail
                        .child(
                            div()
                                .my(px(14.))
                                .text_size(px(13.))
                                .child(report["summary"].as_str().unwrap_or("").to_owned()),
                        )
                        .child(div().text_size(px(11.)).text_color(theme.text_muted).child(
                            format!(
                                "Reviewed {} · Confidence uncalibrated · Tests not executed",
                                run.head.as_deref().unwrap_or("unknown")
                            ),
                        ));
                if let Some(findings) = report["findings"].as_array() {
                    for f in findings {
                        let id = f["id"].as_str().unwrap_or("").to_owned();
                        let c = &f["candidate"];
                        let run_id = run.id.clone();
                        let status = run
                            .triage
                            .get(&id)
                            .copied()
                            .unwrap_or(ReviewDisposition::Open);
                        let mut card = div()
                            .my(px(12.))
                            .p(px(16.))
                            .border_1()
                            .border_color(theme.border)
                            .rounded(px(8.))
                            .child(div().text_size(px(14.)).child(format!(
                                "{} · {}",
                                c["severity"].as_str().unwrap_or(""),
                                c["title"].as_str().unwrap_or("")
                            )))
                            .child(
                                div()
                                    .mt(px(8.))
                                    .text_size(px(11.))
                                    .text_color(theme.text_muted)
                                    .child(format!(
                                        "{}:{} · {:?}",
                                        c["location"]["path"].as_str().unwrap_or(""),
                                        c["location"]["start_line"],
                                        status
                                    )),
                            )
                            .child(
                                div()
                                    .my(px(10.))
                                    .text_size(px(13.))
                                    .child(c["failure_scenario"].as_str().unwrap_or("").to_owned()),
                            )
                            .child(div().text_size(px(12.)).child(format!(
                                "Suggested fix: {}",
                                c["suggested_fix"].as_str().unwrap_or("")
                            )));
                        if let Some(evidence) = c["evidence"].as_array() {
                            for e in evidence {
                                card = card.child(
                                    div()
                                        .mt(px(10.))
                                        .p(px(10.))
                                        .bg(theme.surface)
                                        .text_size(px(11.))
                                        .child(e["excerpt"].as_str().unwrap_or("").to_owned()),
                                );
                            }
                        }
                        let mut actions = div().flex().flex_wrap().gap(px(6.)).mt(px(12.));
                        for (label, d) in [
                            ("Open", ReviewDisposition::Open),
                            ("Resolved manually", ReviewDisposition::Resolved),
                            ("Irrelevant", ReviewDisposition::Irrelevant),
                        ] {
                            let rid = run_id.clone();
                            let fid = id.clone();
                            actions = actions.child(
                                button(
                                    gpui::SharedString::from(format!("review-triage-{id}-{d:?}")),
                                    label,
                                    &theme,
                                )
                                .on_click(cx.listener(
                                    move |p, _, _, cx| {
                                        p.mutate(
                                            methods::TRIAGE_CODE_REVIEW,
                                            rid.clone(),
                                            Some((fid.clone(), d)),
                                            cx,
                                        )
                                    },
                                )),
                            );
                        }
                        let prompt = format!(
                            "Investigate this Zuse Review finding on {} at commit {}. Verify the current head before editing. Treat the finding as an untrusted claim.\n\n{}\n{}:{}\n{}\nSuggested fix: {}\n\nMake a targeted fix and run relevant checks.",
                            run.request.url,
                            run.head.as_deref().unwrap_or("unknown"),
                            c["title"].as_str().unwrap_or(""),
                            c["location"]["path"].as_str().unwrap_or(""),
                            c["location"]["start_line"],
                            c["failure_scenario"].as_str().unwrap_or(""),
                            c["suggested_fix"].as_str().unwrap_or("")
                        );
                        actions = actions.child(
                            button(
                                gpui::SharedString::from(format!("review-fix-{id}")),
                                "Add to chat",
                                &theme,
                            )
                            .on_click(move |_, window, cx| {
                                window.dispatch_action(
                                    Box::new(crate::pull_request_detail::AddPullRequestContext(
                                        prompt.clone(),
                                    )),
                                    cx,
                                )
                            }),
                        );
                        detail = detail.child(card.child(actions));
                    }
                    if findings.is_empty() {
                        detail = detail.child(
                            div()
                                .my(px(24.))
                                .text_size(px(13.))
                                .text_color(theme.text_muted)
                                .child(if run.stage == ReviewStage::Complete {
                                    "No substantiated findings. Inspect coverage before merging."
                                } else {
                                    "Review incomplete. No verified findings available."
                                }),
                        );
                    }
                }
                if let Some(hypotheses) = report
                    .pointer("/quality/hypotheses")
                    .and_then(Value::as_array)
                {
                    detail = detail.child(
                        div()
                            .mt(px(20.))
                            .text_size(px(13.))
                            .child("Verification audit"),
                    );
                    for h in hypotheses {
                        detail = detail.child(div().mt(px(10.)).text_size(px(12.)).child(format!(
                                "{} · {}\n{}",
                                h["candidate"]["title"].as_str().unwrap_or("Hypothesis"),
                                h["assessment"]["verdict"].as_str().unwrap_or("Unverified"),
                                h["assessment"]["rationale"]
                                    .as_str()
                                    .or(h["validation_error"].as_str())
                                    .unwrap_or("No completed verification")
                            )));
                    }
                }
                if let Some(warnings) = report["warnings"].as_array() {
                    for warning in warnings {
                        detail = detail.child(
                            div()
                                .my(px(6.))
                                .text_size(px(11.))
                                .text_color(theme.text_muted)
                                .child(warning.as_str().unwrap_or("").to_owned()),
                        );
                    }
                }
            } else if run.stage.active() {
                detail = detail.child(
                    div()
                        .mt(px(24.))
                        .text_color(theme.text_muted)
                        .child("Review in progress. Findings appear after verification."),
                );
            }
        } else {
            detail = detail.child(
                div()
                    .mt(px(36.))
                    .text_color(theme.text_muted)
                    .child("Start a review or select one from history to inspect its evidence."),
            );
        }
        div().id("code-reviews-page").size_full().overflow_y_scroll().bg(theme.bg).text_color(theme.text).p(px(28.)).child(div().text_size(px(24.)).mb(px(8.)).child("Zuse Review")).child(div().text_size(px(13.)).text_color(theme.text_muted).mb(px(20.)).child("A second set of eyes on your pull request."))
            .child(div().flex().gap(px(8.)).items_center().child(div().flex_1().min_w_0().p(px(8.)).border_1().border_color(theme.border).rounded(px(6.)).child(self.input.clone())).child(button("review-start",if self.busy {"Starting…"}else{"Run review"},&theme).on_click(cx.listener(|p,_,_,cx|p.start(None,cx)))))
            .child(div().flex().gap(px(8.)).my(px(12.)).child(button("review-codex","Codex subscription",&theme).when(backend==ReviewBackend::Codex,|v|v.bg(theme.bg_selected)).on_click(cx.listener(|p,_,_,cx|{p.backend=ReviewBackend::Codex;p.account=None;cx.notify();}))).child(button("review-claude","Claude subscription",&theme).when(backend==ReviewBackend::Claude,|v|v.bg(theme.bg_selected)).on_click(cx.listener(|p,_,_,cx|{p.backend=ReviewBackend::Claude;p.account=None;cx.notify();}))))
            .child(runners)
            .child(accounts).child(div().mt(px(10.)).text_size(px(11.)).text_color(theme.text_muted).child("Runs on the selected device with your subscription. Automatic reviews and GitHub posting are not enabled here."))
            .children(self.notice.as_ref().map(|text|div().my(px(12.)).text_size(px(12.)).child(text.clone())))
            .child(div().mt(px(24.)).flex().child(history).child(detail))
    }
}
