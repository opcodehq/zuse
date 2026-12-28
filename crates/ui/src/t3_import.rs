//! Import from T3 Code: one dialog for every connected computer, because each
//! reads its own T3 Code data. The import runs in that computer's engine and
//! goes on with the dialog closed; reopening it picks up where it is.
use crate::{popover, settings::widgets, state::AppState, theme::Theme};
use gpui::{prelude::*, *};
use serde_json::json;
use std::time::Duration;
use zuse_protocol::t3_import::{self as wire, Report, Run, Status};

gpui::actions!(t3_import, [OpenT3Import]);

const POLL: Duration = Duration::from_millis(500);

/// A computer that may have T3 Code data, and the state that reaches it.
#[derive(Clone)]
pub(crate) struct Computer {
    pub(crate) device: String,
    pub(crate) name: String,
    pub(crate) state: Entity<AppState>,
}

struct Row {
    computer: Computer,
    /// `None` until the computer has answered.
    status: Option<Result<Status, String>>,
    follow: Option<Task<()>>,
}
impl Row {
    fn importable(&self) -> bool {
        matches!(&self.status, Some(Ok(status))
            if status.remaining > 0 && !matches!(status.run, Run::Running { .. }))
    }
}

pub(crate) struct T3Import {
    visible: bool,
    focus: FocusHandle,
    focus_pending: bool,
    rows: Vec<Row>,
    /// In a team workspace, the connected computers left out because they
    /// belong to the personal one. `None` when every computer is listed.
    personal: Option<Vec<String>>,
}

fn count(n: usize, one: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {one}s")
    }
}
/// "8 threads in 2 projects", or how many are new since the last import.
pub(crate) fn found(status: &Status) -> String {
    if (1..status.threads).contains(&status.remaining) {
        return count(status.remaining, "new thread");
    }
    format!(
        "{} in {}",
        count(status.threads, "thread"),
        count(status.projects, "project")
    )
}
fn finished(report: &Report) -> String {
    let mut line = format!("Imported {}", count(report.threads, "thread"));
    let kept: Vec<_> = [
        (report.settled, "settled"),
        (report.snoozed, "snoozed"),
        (report.archived, "archived"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, state)| format!("{n} {state}"))
    .collect();
    if !kept.is_empty() {
        line += &format!(" ({})", kept.join(", "));
    }
    if report.failed > 0 {
        line += &format!(". {} could not be read", count(report.failed, "thread"));
    }
    if report.missing_attachments > 0 {
        line += &format!(
            ". {} no longer on disk",
            count(report.missing_attachments, "attached file")
        );
    }
    line
}
fn line(status: &Option<Result<Status, String>>) -> String {
    let status = match status {
        None => return "Looking for T3 Code…".into(),
        Some(Err(message)) => return message.clone(),
        Some(Ok(status)) => status,
    };
    match &status.run {
        Run::Running { total: 0, .. } => "Starting import…".into(),
        Run::Running { completed, total } => format!("Importing {} of {total}…", completed + 1),
        Run::Failed { message } => message.clone(),
        Run::Done { report } if report.threads + report.failed > 0 => finished(report),
        _ if !status.found => "T3 Code not found".into(),
        _ if status.threads == 0 => "No threads to import".into(),
        _ if status.remaining == 0 => "Everything is imported".into(),
        _ => found(status),
    }
}

/// Why connected computers in the personal workspace are not listed here.
fn left_out(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => {
            format!("{one} belongs to your personal workspace. Switch to it to import from there.")
        }
        [one, two] => format!(
            "{one} and {two} belong to your personal workspace. Switch to it to import from them."
        ),
        [rest @ .., last] => format!(
            "{} and {last} belong to your personal workspace. Switch to it to import from them.",
            rest.join(", ")
        ),
    }
}

/// Ask the computer once, or start its import.
pub(crate) fn ask(
    computer: &Computer,
    method: &'static str,
    cx: &App,
) -> Task<Result<Status, String>> {
    let Some(engine) = crate::computers::serving_engine(computer.state.read(cx), cx) else {
        return Task::ready(Err("Not connected".into()));
    };
    let params = json!({ "targetDeviceId": computer.device });
    let job = gpui_tokio::Tokio::spawn(cx, async move {
        crate::onboarding::ask_in_open_workspace(&engine, method, params).await
    });
    cx.background_spawn(async move {
        match job.await {
            Ok(Ok(value)) => serde_json::from_value(value).map_err(|e| e.to_string()),
            Ok(Err(zuse_rpc::RpcError::UnknownMethod(_))) => {
                Err("Update Zuse on this computer to import from it".into())
            }
            Ok(Err(error)) => Err(error.to_string()),
            Err(error) => Err(error.to_string()),
        }
    })
}

/// The dialog closed, so what is left to import may have changed.
pub(crate) struct Closed;
impl EventEmitter<Closed> for T3Import {}

impl T3Import {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        Self {
            visible: false,
            focus: cx.focus_handle(),
            focus_pending: false,
            rows: Vec::new(),
            personal: None,
        }
    }
    pub(crate) fn is_open(&self) -> bool {
        self.visible
    }
    pub(crate) fn open(
        &mut self,
        computers: Vec<Computer>,
        personal: Option<Vec<String>>,
        cx: &mut Context<Self>,
    ) {
        self.visible = true;
        self.focus_pending = true;
        self.personal = personal;
        self.rows = computers
            .into_iter()
            .map(|computer| Row {
                computer,
                status: None,
                follow: None,
            })
            .collect();
        for index in 0..self.rows.len() {
            self.follow(index, wire::STATUS, cx);
        }
        cx.notify();
    }
    pub(crate) fn close(&mut self, cx: &mut Context<Self>) {
        self.visible = false;
        self.rows.clear();
        self.personal = None;
        cx.emit(Closed);
        cx.notify();
    }
    fn start(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.rows.get(index).is_some_and(Row::importable) {
            return;
        }
        if let Some(Ok(status)) = &mut self.rows[index].status {
            status.run = Run::Running {
                completed: 0,
                total: 0,
            };
        }
        self.follow(index, wire::START, cx);
        cx.notify();
    }
    /// Look again at a computer that did not answer. It may still be importing.
    fn ask_again(&mut self, index: usize, cx: &mut Context<Self>) {
        self.rows[index].status = None;
        self.follow(index, wire::STATUS, cx);
        cx.notify();
    }
    fn start_all(&mut self, cx: &mut Context<Self>) {
        for index in 0..self.rows.len() {
            self.start(index, cx);
        }
    }
    /// Send `method`, then keep asking while that computer imports.
    fn follow(&mut self, index: usize, method: &'static str, cx: &mut Context<Self>) {
        let computer = self.rows[index].computer.clone();
        self.rows[index].follow = Some(cx.spawn(async move |this, cx| {
            let mut method = method;
            loop {
                let Ok(reply) = this.update(cx, |_, cx| ask(&computer, method, cx)) else {
                    return;
                };
                let reply = reply.await;
                method = wire::STATUS;
                let running =
                    matches!(&reply, Ok(status) if matches!(status.run, Run::Running { .. }));
                let shown = this.update(cx, |this, cx| {
                    if let Some(row) = this.rows.get_mut(index) {
                        row.status = Some(reply);
                    }
                    cx.notify();
                });
                if shown.is_err() || !running {
                    return;
                }
                cx.background_executor().timer(POLL).await;
            }
        }));
    }
    #[cfg(test)]
    pub(crate) fn shown_computers(&self) -> Vec<(String, String)> {
        self.rows
            .iter()
            .map(|row| (row.computer.device.clone(), row.computer.name.clone()))
            .collect()
    }
    #[cfg(test)]
    pub(crate) fn personal_names(&self) -> Option<Vec<String>> {
        self.personal.clone()
    }
}

impl Render for T3Import {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.visible {
            return div().into_any_element();
        }
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus, cx);
        }
        let theme = Theme::of(cx).for_popup();
        let importable = self.rows.iter().filter(|row| row.importable()).count();
        let mut list = widgets::section_card(&theme).mt_4();
        for (index, row) in self.rows.iter().enumerate() {
            let silent = matches!(&row.status, Some(Err(_)));
            let retry = silent
                || matches!(&row.status, Some(Ok(status)) if matches!(status.run, Run::Failed { .. }));
            list = list.child(
                widgets::card_row(&theme, index == 0)
                    .child(widgets::row_copy(
                        &theme,
                        &row.computer.name,
                        &line(&row.status),
                    ))
                    .when(silent || row.importable(), |v| {
                        let label = if retry { "Try again" } else { "Import" };
                        v.child(
                            widgets::text_action(&theme, widgets::ActionTone::Outlined, label)
                                .id(("t3-import-computer", index))
                                .role(Role::Button)
                                .aria_label(format!("{label}: {}", row.computer.name))
                                .tab_index(0)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if silent {
                                        this.ask_again(index, cx);
                                    } else {
                                        this.start(index, cx);
                                    }
                                })),
                        )
                    }),
            );
        }
        // The standard sidebar leaves them out, which would look like a loss.
        let put_away = self.rows.iter().any(|row| {
            matches!(&row.status, Some(Ok(Status { run: Run::Done { report }, .. }))
                if report.settled + report.snoozed > 0)
        });
        let personal_note = self
            .personal
            .as_deref()
            .filter(|names| !names.is_empty())
            .map(left_out);
        let body = if self.personal.is_some() {
            "Bring over your projects and threads. Settled, snoozed and archived threads stay that way, and nothing changes in T3 Code."
        } else {
            "Bring over your projects and threads. Settled, snoozed and archived threads stay that way, and nothing changes in T3 Code. Other computers show up here while they are connected."
        };
        let mut footer = popover::dialog_footer(&theme).child(
            popover::btn_ghost(&theme, "Close", "t3-import-close")
                .id("t3-import-close")
                .role(Role::Button)
                .tab_index(0)
                .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
        );
        if importable > 1 {
            footer = footer.child(
                popover::btn_primary(&theme, "Import all")
                    .id("t3-import-all")
                    .role(Role::Button)
                    .tab_index(0)
                    .on_click(cx.listener(|this, _, _, cx| this.start_all(cx))),
            );
        }
        let card = popover::dialog_card(&theme)
            .id("t3-import-dialog")
            .role(Role::Dialog)
            .track_focus(&self.focus)
            .w(px(480.))
            .max_w(window.viewport_size().width - px(32.))
            .max_h(window.viewport_size().height - px(32.))
            .overflow_y_scroll()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close(cx);
                    cx.stop_propagation();
                }
            }))
            .child(popover::dialog_title(&theme, "Import from T3 Code"))
            .child(div().mt_2().child(popover::dialog_body(&theme, body)))
            .child(list)
            .when_some(personal_note, |card, note| {
                card.child(div().mt_3().child(popover::dialog_body(&theme, note)))
            })
            .when(put_away, |card| {
                card.child(div().mt_3().child(popover::dialog_body(
                    &theme,
                    "To see settled and snoozed threads, open View options above the thread list and choose Activity.",
                )))
            })
            .child(footer);
        popover::modal(
            "t3-import-modal",
            window.viewport_size(),
            card.into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    fn status(threads: usize, remaining: usize, run: Run) -> Option<Result<Status, String>> {
        Some(Ok(Status {
            found: true,
            projects: 1,
            threads,
            remaining,
            run,
        }))
    }

    #[test]
    fn each_computer_says_what_it_has_or_did() {
        assert_eq!(line(&None), "Looking for T3 Code…");
        assert_eq!(line(&Some(Ok(Status::default()))), "T3 Code not found");
        assert_eq!(line(&status(8, 8, Run::Idle)), "8 threads in 1 project");
        assert_eq!(line(&status(8, 1, Run::Idle)), "1 new thread");
        assert_eq!(line(&status(8, 0, Run::Idle)), "Everything is imported");
        let running = Run::Running {
            completed: 2,
            total: 8,
        };
        assert_eq!(line(&status(0, 0, running)), "Importing 3 of 8…");
        let report = Report {
            threads: 8,
            settled: 5,
            archived: 1,
            failed: 1,
            ..Default::default()
        };
        assert_eq!(
            line(&status(9, 1, Run::Done { report })),
            "Imported 8 threads (5 settled, 1 archived). 1 thread could not be read"
        );
        // A second visit after an import that had nothing to do.
        let nothing = Run::Done {
            report: Report::default(),
        };
        assert_eq!(line(&status(8, 0, nothing)), "Everything is imported");
    }

    #[test]
    fn left_out_names_the_personal_workspace_computers_it_leaves_out() {
        assert_eq!(
            left_out(&["WSL (Ubuntu)".to_owned()]),
            "WSL (Ubuntu) belongs to your personal workspace. Switch to it to import from there."
        );
        assert_eq!(
            left_out(&["WSL (Ubuntu)".to_owned(), "Studio".to_owned()]),
            "WSL (Ubuntu) and Studio belong to your personal workspace. Switch to it to import from them."
        );
        assert_eq!(
            left_out(&["A".to_owned(), "B".to_owned(), "C".to_owned()]),
            "A, B and C belong to your personal workspace. Switch to it to import from them."
        );
    }

    #[gpui::test]
    fn a_computer_without_a_connection_does_not_block_the_others(cx: &mut gpui::TestAppContext) {
        let import = cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::default());
            let state = cx.new(|_| AppState::new());
            let import = cx.new(T3Import::new);
            import.update(cx, |import, cx| {
                let computers = ["here", "wsl"].map(|id| Computer {
                    device: id.into(),
                    name: id.into(),
                    state: state.clone(),
                });
                import.open(computers.into(), Some(vec!["WSL (Ubuntu)".to_owned()]), cx);
            });
            import
        });
        cx.run_until_parked();
        import.update(cx, |import, cx| {
            assert_eq!(import.rows.len(), 2);
            assert_eq!(import.personal, Some(vec!["WSL (Ubuntu)".to_owned()]));
            assert_eq!(line(&import.rows[0].status), "Not connected");
            import.rows[1].status = status(3, 3, Run::Idle);
            import.start_all(cx);
            assert!(import.rows[0].follow.is_some());
            assert_eq!(line(&import.rows[1].status), "Starting import…");
            assert!(!import.rows[1].importable(), "one import per computer");
            import.close(cx);
            assert!(!import.visible);
            assert_eq!(import.personal, None);
        });
    }
}
