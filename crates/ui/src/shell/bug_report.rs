//! "Report a bug": a person's report becomes an issue in Zuse's own public
//! repository without leaving the app, from the GitHub account this computer
//! is signed in to. The app log goes along only when they switch it on, and
//! the dialog shows exactly the text that would be posted.
use super::*;
use crate::settings::widgets;
use zuse_rpc::{RpcError, capability_errors};

const ISSUES: &str = "https://github.com/opcodehq/zuse/issues";
const TITLE_CHARS: usize = 200;
const DETAILS_BYTES: usize = 12_000;
/// With the details it stays under what GitHub takes for one issue.
const LOG_BYTES: usize = 44_000;
/// A longer address is cut or refused on its way to GitHub.
const ADDRESS_BYTES: usize = 7_000;
/// Seven lines of what happened; longer text scrolls and the dialog stays put.
const DETAILS_HEIGHT: f32 = 140.0;

pub(super) struct BugReport {
    open: bool,
    title: Entity<ComposerInput>,
    details: Entity<ComposerInput>,
    log: Log,
    show_log: bool,
    failure: Option<Failure>,
    sending: Option<Task<()>>,
    focus_pending: bool,
    _events: [Subscription; 2],
}

/// The app log in the report. Read only once it is switched on.
enum Log {
    Off,
    Reading(#[allow(dead_code)] Task<()>),
    On(SharedString),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure {
    /// Nobody is signed in to GitHub on this computer.
    SignedOut,
    /// No clear answer: the issue may exist.
    Unanswered,
    Refused,
}

impl Failure {
    fn of(error: &RpcError) -> Self {
        match error {
            RpcError::Capability(code)
                if code == capability_errors::PULL_REQUESTS_AUTHENTICATION
                    || code == capability_errors::PULL_REQUESTS_CLI_UNAVAILABLE =>
            {
                Self::SignedOut
            }
            RpcError::Capability(code)
                if code == capability_errors::PULL_REQUESTS_RATE_LIMITED
                    || code == capability_errors::PULL_REQUESTS_COMMAND_FAILED =>
            {
                Self::Refused
            }
            _ => Self::Unanswered,
        }
    }

    fn text(self) -> &'static str {
        match self {
            Self::SignedOut => {
                "This computer isn't signed in to GitHub. Your report opens there, ready to post."
            }
            Self::Unanswered => {
                "GitHub didn't confirm the issue. Check whether it's there before you send it again."
            }
            Self::Refused => {
                "GitHub didn't take the issue. Your report opens there, ready to post."
            }
        }
    }
}

/// The issue's text: what the person wrote, the version and system, and the
/// log when they attached it.
fn body(details: &str, log: Option<&str>) -> String {
    let mut body = String::new();
    let details = details.trim();
    if !details.is_empty() {
        body.push_str(details);
        body.push_str("\n\n---\n");
    }
    body.push_str(&format!(
        "Zuse {} on {} ({})\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
    ));
    if let Some(log) = log {
        body.push_str(&format!(
            "\n<details><summary>App log</summary>\n\n````text\n{}\n````\n\n</details>\n",
            log.trim_end()
        ));
    }
    body
}

/// GitHub's own form with the report in it. When the text is too long for an
/// address it comes back as well, to be pasted there.
fn form(title: &str, body: String) -> (String, Option<String>) {
    let address = |body: Option<&str>| {
        let mut url = url::Url::parse(&format!("{ISSUES}/new")).expect("a fixed address");
        url.query_pairs_mut().append_pair("title", title);
        if let Some(body) = body {
            url.query_pairs_mut().append_pair("body", body);
        }
        String::from(url)
    };
    let whole = address(Some(&body));
    if whole.len() <= ADDRESS_BYTES {
        (whole, None)
    } else {
        (address(None), Some(body))
    }
}

impl BugReport {
    fn text(&self, cx: &App) -> (String, String) {
        let log = match &self.log {
            Log::On(log) => Some(log.as_ref()),
            Log::Off | Log::Reading(_) => None,
        };
        (
            self.title.read(cx).text().trim().to_owned(),
            body(self.details.read(cx).text(), log),
        )
    }

    /// Why it can't be sent yet, in words once there is something to say.
    fn blocked(&self, cx: &App) -> Option<Option<&'static str>> {
        if self.title.read(cx).text().trim().chars().count() > TITLE_CHARS {
            Some(Some("Use a shorter title."))
        } else if self.details.read(cx).text().len() > DETAILS_BYTES {
            Some(Some("Shorten what happened a little."))
        } else if self.title.read(cx).text().trim().is_empty()
            || self.sending.is_some()
            || matches!(self.log, Log::Reading(_))
        {
            Some(None)
        } else {
            None
        }
    }
}

impl Shell {
    pub(super) fn bug_report_open(&self) -> bool {
        self.bug_report.as_ref().is_some_and(|report| report.open)
    }

    /// Opens on what was written before, if it wasn't sent. The log is off
    /// every time.
    pub(super) fn open_bug_report(&mut self, cx: &mut Context<Self>) {
        if let Some(report) = &mut self.bug_report {
            report.open = true;
            report.focus_pending = true;
            if report.sending.is_none() {
                report.log = Log::Off;
                report.show_log = false;
            }
            cx.notify();
            return;
        }
        let title = cx.new(|cx| {
            ComposerInput::new("What went wrong?", cx)
                .with_single_line()
                .with_tab_stop()
        });
        let details = cx.new(|cx| {
            ComposerInput::new("What happened, and what did you expect?", cx)
                .with_enter_newline()
                .with_tab_stop()
                .with_viewport_height(DETAILS_HEIGHT)
        });
        let events = [&title, &details].map(|input| {
            cx.subscribe(input, |this: &mut Shell, _, event, cx| match event {
                ComposerInputEvent::Submitted | ComposerInputEvent::ModifiedSubmitted => {
                    this.send_bug_report(cx)
                }
                ComposerInputEvent::Edited => cx.notify(),
                _ => {}
            })
        });
        self.bug_report = Some(BugReport {
            open: true,
            title,
            details,
            log: Log::Off,
            show_log: false,
            failure: None,
            sending: None,
            focus_pending: true,
            _events: events,
        });
        cx.notify();
    }

    /// Closes the dialog and keeps the text; one being sent goes on.
    pub(super) fn close_bug_report(&mut self, cx: &mut Context<Self>) {
        if let Some(report) = &mut self.bug_report {
            report.open = false;
        }
        self.focus_composer(cx);
        cx.notify();
    }

    fn toggle_bug_report_log(&mut self, cx: &mut Context<Self>) {
        let Some(report) = &mut self.bug_report else {
            return;
        };
        if report.sending.is_some() {
            return;
        }
        if !matches!(report.log, Log::Off) {
            report.log = Log::Off;
            report.show_log = false;
            cx.notify();
            return;
        }
        let read = crate::diagnostics::recent(LOG_BYTES, cx);
        report.log = Log::Reading(cx.spawn(async move |this, cx| {
            let log = read.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(report) = &mut this.bug_report {
                    report.log = log.map_or(Log::Off, |log| Log::On(log.into()));
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn send_bug_report(&mut self, cx: &mut Context<Self>) {
        let Some(report) = &self.bug_report else {
            return;
        };
        if !report.open || report.blocked(cx).is_some() {
            return;
        }
        let (title, body) = report.text(cx);
        let engine = crate::computers::local_engine(cx);
        let task = cx.spawn(async move |this, cx| {
            let result = match engine {
                Some(engine) => {
                    engine
                        .client()
                        .call(
                            methods::REPORT_BUG,
                            serde_json::json!({ "title": title, "body": body }),
                        )
                        .await
                }
                // Nothing was sent, so GitHub's own form can take it.
                None => Err(RpcError::Capability(
                    capability_errors::PULL_REQUESTS_COMMAND_FAILED.into(),
                )),
            };
            let result = match result {
                Ok(reply) => reply["url"]
                    .as_str()
                    .map(str::to_owned)
                    .ok_or(Failure::Unanswered),
                Err(error) => Err(Failure::of(&error)),
            };
            let _ = this.update(cx, |this, cx| this.bug_report_sent(result, cx));
        });
        if let Some(report) = &mut self.bug_report {
            report.failure = None;
            report.sending = Some(task);
        }
        cx.notify();
    }

    fn bug_report_sent(&mut self, result: Result<String, Failure>, cx: &mut Context<Self>) {
        match result {
            Ok(url) => {
                if self.bug_report.take().is_some_and(|report| report.open) {
                    self.focus_composer(cx);
                }
                crate::toast::success_with_action(
                    cx,
                    "Thanks. Your report is on GitHub.",
                    url.clone(),
                    "View issue",
                    move |_, cx| cx.open_url(&url),
                );
            }
            Err(failure) => {
                if let Some(report) = &mut self.bug_report {
                    report.sending = None;
                    report.failure = Some(failure);
                    if !report.open {
                        crate::toast::error(cx, failure.text());
                    }
                }
            }
        }
        cx.notify();
    }

    /// The way on after a failure: the issue list when it may exist already,
    /// else GitHub's own form with the report in it.
    fn continue_bug_report_on_github(&mut self, cx: &mut Context<Self>) {
        let Some(report) = &self.bug_report else {
            return;
        };
        if report.failure == Some(Failure::Unanswered) {
            cx.open_url(ISSUES);
            return;
        }
        let (title, body) = report.text(cx);
        let (url, paste) = form(&title, body);
        if let Some(body) = paste {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(body));
            crate::toast::info(cx, "Report copied. Paste it into the issue.");
        }
        cx.open_url(&url);
        self.close_bug_report(cx);
    }

    pub(super) fn render_bug_report(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let report = self.bug_report.as_mut().filter(|report| report.open)?;
        if std::mem::take(&mut report.focus_pending) {
            window.focus(&report.title.focus_handle(cx), cx);
        }
        let theme = Theme::of(cx).for_popup();
        let report = self.bug_report.as_ref()?;
        let sending = report.sending.is_some();
        let blocked = report.blocked(cx);
        let attached = !matches!(report.log, Log::Off);
        let log = match &report.log {
            Log::On(log) => Some(log.clone()),
            Log::Off | Log::Reading(_) => None,
        };
        let show_log = report.show_log;
        let failure = report.failure;
        let details_focus = report.details.focus_handle(cx);
        let switch = widgets::toggle_switch(&theme, attached, "bug-report-log")
            .id("bug-report-log")
            .debug_selector(|| "bug-report-log".into())
            .role(gpui::Role::Switch)
            .aria_label("Attach app log")
            .aria_toggled(if attached {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .tab_index(0)
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.toggle_bug_report_log(cx)));
        let card = popover::dialog_card(&theme)
            .id("bug-report")
            .debug_selector(|| "bug-report".into())
            .w(px(640.0))
            .child(popover::dialog_title(&theme, "Report a bug"))
            .child(div().mt(px(16.0)).child(popover::dialog_field(
                report.title.clone().into_any_element(),
            )))
            .child(
                div().mt(px(8.0)).child(
                    popover::dialog_field(report.details.clone().into_any_element())
                        .h(px(DETAILS_HEIGHT + 18.0))
                        .cursor_text()
                        // The empty part below the text is the field too.
                        .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                            window.focus(&details_focus, cx)
                        }),
                ),
            )
            .child(
                div()
                    .mt(px(14.0))
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(div().flex_1().min_w_0().child(widgets::row_copy(
                        &theme,
                        "Attach app log",
                        "Recent times, codes and ids. No message text or file names.",
                    )))
                    .when(log.is_some(), |row| {
                        row.child(
                            popover::btn_ghost(
                                &theme,
                                if show_log { "Hide" } else { "Show" },
                                "bug-report-show-log",
                            )
                            .id("bug-report-show-log")
                            .debug_selector(|| "bug-report-show-log".into())
                            .tab_index(0)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(report) = &mut this.bug_report {
                                    report.show_log = !report.show_log;
                                    cx.notify();
                                }
                            })),
                        )
                    })
                    .child(switch),
            )
            .when_some(log.filter(|_| show_log), |card, log| {
                card.child(
                    div()
                        .id("bug-report-log-text")
                        .mt(px(10.0))
                        .max_h(px(140.0))
                        .overflow_y_scroll()
                        .p(px(10.0))
                        .rounded(px(8.0))
                        .bg(crate::theme::wash(0.04))
                        .font_family(theme.font_mono.clone())
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .child(SensitiveText::new(log)),
                )
            })
            .when_some(
                blocked.flatten().or_else(|| failure.map(Failure::text)),
                |card, text| card.child(widgets::error_strip(&theme, text)),
            )
            .child(
                popover::dialog_footer(&theme)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(crate::typography::text_xs())
                            .text_color(theme.text_muted)
                            .child("Posted publicly from your GitHub account"),
                    )
                    .child(
                        popover::btn_ghost(&theme, "Cancel", "bug-report-cancel")
                            .id("bug-report-cancel")
                            .tab_index(0)
                            .on_click(cx.listener(|this, _, _, cx| this.close_bug_report(cx))),
                    )
                    .when_some(failure, |footer, failure| {
                        let label = match failure {
                            Failure::Unanswered => "See issues",
                            Failure::SignedOut | Failure::Refused => "Open on GitHub",
                        };
                        footer.child(
                            popover::btn_primary(&theme, label)
                                .id("bug-report-github")
                                .debug_selector(|| "bug-report-github".into())
                                .tab_index(0)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.continue_bug_report_on_github(cx)
                                })),
                        )
                    })
                    // Signing in meanwhile is common; trying again stays one click.
                    .child(
                        match failure {
                            None => popover::btn_primary(
                                &theme,
                                if sending {
                                    "Creating…"
                                } else {
                                    "Create issue"
                                },
                            ),
                            Some(_) => popover::btn_ghost(&theme, "Try again", "bug-report-send"),
                        }
                        .id("bug-report-send")
                        .debug_selector(|| "bug-report-send".into())
                        .tab_index(0)
                        .opacity(if blocked.is_some() { 0.5 } else { 1.0 })
                        .on_click(cx.listener(|this, _, _, cx| this.send_bug_report(cx))),
                    ),
            );
        Some(popover::modal(
            "bug-report-dialog",
            viewport,
            card.into_any_element(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_is_in_the_issue_only_when_attached() {
        let without = body("  The list jumps.  ", None);
        assert!(without.starts_with("The list jumps.\n\n---\nZuse "));
        assert!(!without.contains("App log"));
        let with = body("", Some("Zuse diagnostics\ncode=settings-kept\n"));
        assert!(with.starts_with("Zuse "));
        assert!(with.contains("````text\nZuse diagnostics\ncode=settings-kept\n````"));
    }

    /// The longest report the dialog takes is one the engine takes.
    #[test]
    fn the_longest_report_fits_one_issue() {
        let longest = body(
            &"d".repeat(DETAILS_BYTES),
            Some(&"l".repeat(LOG_BYTES + 1_000)),
        );
        assert!(longest.len() < 60_000, "{}", longest.len());
    }

    #[test]
    fn a_long_report_is_pasted_instead_of_cut() {
        let (url, paste) = form("Tabs & more", "short #1".into());
        assert_eq!(paste, None);
        assert_eq!(
            url,
            "https://github.com/opcodehq/zuse/issues/new?title=Tabs+%26+more&body=short+%231"
        );
        let long = "line\n".repeat(4_000);
        let (url, paste) = form("Tabs", long.clone());
        assert_eq!(
            url,
            "https://github.com/opcodehq/zuse/issues/new?title=Tabs"
        );
        assert_eq!(paste, Some(long));
    }

    #[test]
    fn only_an_unclear_answer_warns_that_the_issue_may_exist() {
        let of = |code: &str| Failure::of(&RpcError::Capability(code.into()));
        assert_eq!(
            of(capability_errors::PULL_REQUESTS_AUTHENTICATION),
            Failure::SignedOut
        );
        assert_eq!(
            of(capability_errors::PULL_REQUESTS_COMMAND_FAILED),
            Failure::Refused
        );
        for unclear in [
            capability_errors::PULL_REQUESTS_TIMEOUT,
            capability_errors::PULL_REQUESTS_DECODE,
        ] {
            assert_eq!(of(unclear), Failure::Unanswered);
        }
    }

    /// Written text survives closing, the log's permission doesn't, and
    /// nothing is sent without a title.
    #[gpui::test]
    fn closing_keeps_the_text_and_forgets_the_log(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
        });
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            Shell::new(
                state,
                EngineBootConfig {
                    target: None,
                    data_dir: dir.path().into(),
                    ipc_port: 0,
                    edge_url: "http://127.0.0.1:1".into(),
                    edge_token: None,
                    org_id: None,
                    workos_client_id: None,
                    default_harness: zuse_protocol::HarnessId::Mock,
                },
                cx,
            )
        });
        window
            .update(cx, |shell, _, cx| {
                shell.open_bug_report(cx);
                shell.send_bug_report(cx);
                let report = shell.bug_report.as_mut().unwrap();
                assert!(report.sending.is_none());
                report
                    .title
                    .update(cx, |input, cx| input.set_text("Tabs jump", cx));
                report.log = Log::On("code=x".into());
                assert!(shell.overlay_owns_keyboard(cx));
                assert!(shell.capture_escape_surface(cx));
                assert!(!shell.bug_report_open());

                shell.open_bug_report(cx);
                let report = shell.bug_report.as_ref().unwrap();
                assert_eq!(report.text(cx).0, "Tabs jump");
                assert!(matches!(report.log, Log::Off));

                shell.bug_report_sent(Err(Failure::Refused), cx);
                assert!(shell.bug_report_open(), "a failed report stays");
                shell.bug_report_sent(Ok(format!("{ISSUES}/1")), cx);
                assert!(shell.bug_report.is_none());
            })
            .unwrap();
    }
}
