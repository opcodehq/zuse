//! Written commit messages and pull request text. One request at a time, with
//! its own progress, cancel and undo: Git keeps refreshing meanwhile, and the
//! fields stay as they are until text arrives.
use super::*;
use crate::tooltip::TooltipExt;
use zuse_protocol::git_text::{GitText, GitTextKind};

/// Longer than the host gives the model, so its own explanation wins.
const DEADLINE: std::time::Duration = std::time::Duration::from_secs(75);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
    Commit,
    PullRequest,
}

/// What a field holds: the pull request's title and description, or the
/// commit message as the title.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Draft {
    title: String,
    body: String,
}

#[derive(Default)]
pub(super) enum Writing {
    #[default]
    Idle,
    Running {
        id: u64,
        field: Field,
        /// What it is written for.
        text: GitTextKind,
        _deadline: Task<()>,
    },
    /// Put into the field with the next frame.
    Arrived(Field, Draft),
    Failed(Field, String),
    /// Offers what was typed back until the field changes again.
    Replaced {
        field: Field,
        typed: Draft,
        written: Draft,
    },
}

impl GitControls {
    /// Whether the target's computer can write text; without it the panel
    /// doesn't offer to.
    pub fn set_can_write(&mut self, can_write: bool) {
        self.can_write = can_write;
    }

    fn kind(&self, field: Field, cx: &App) -> GitTextKind {
        match field {
            Field::Commit => GitTextKind::CommitMessage,
            Field::PullRequest => {
                let repository = self.pr_repository.read(cx).value().trim().to_owned();
                GitTextKind::PullRequest {
                    base: self.pr_base.read(cx).value().trim().to_owned(),
                    base_repository: (!repository.is_empty()).then_some(repository),
                }
            }
        }
    }

    fn start_writing(&mut self, field: Field, cx: &mut Context<Self>) {
        if matches!(self.pending, Some((_, true))) {
            return;
        }
        let text = self.kind(field, cx);
        let Some(target) = self.target.as_ref().filter(|t| !t.archived) else {
            return;
        };
        let params = json!({"chatId":target.chat_id,"cwd":target.cwd,"targetDeviceId":target.device_id,"text":text});
        self.next = self.next.wrapping_add(1);
        let id = self.next;
        self.writing = Writing::Running {
            id,
            field,
            text,
            _deadline: cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DEADLINE).await;
                let _ = this.update(cx, |panel, cx| {
                    let late = tr(cx, msg::native::git_write_timed_out).to_string();
                    panel.written(id, Err(late), cx);
                    panel.cancel_request(cx);
                });
            }),
        };
        cx.emit(Request {
            id,
            method: methods::WRITE_GIT_TEXT,
            params,
        });
        cx.notify();
    }

    /// Ask the host to drop the request: no text will be used.
    fn cancel_request(&self, cx: &mut Context<Self>) {
        cx.emit(Request {
            id: 0,
            method: methods::WRITE_GIT_TEXT,
            params: json!({}),
        });
    }

    pub(super) fn stop_writing(&mut self, cx: &mut Context<Self>) {
        if matches!(self.writing, Writing::Running { .. }) {
            self.cancel_request(cx);
        }
        self.writing = Writing::Idle;
        cx.notify();
    }

    /// Closing the pull request sheet leaves the commit message as it is.
    pub(super) fn leave_pull_request(&mut self, cx: &mut Context<Self>) {
        self.creating_pr = false;
        if let Writing::Running { field, .. }
        | Writing::Arrived(field, _)
        | Writing::Failed(field, _)
        | Writing::Replaced { field, .. } = self.writing
            && field == Field::PullRequest
        {
            self.stop_writing(cx);
        }
        cx.notify();
    }

    /// The host's answer to a `WriteGitText` request.
    pub fn written(&mut self, id: u64, result: Result<Value, String>, cx: &mut Context<Self>) {
        let Writing::Running {
            id: current, field, ..
        } = self.writing
        else {
            return;
        };
        if current != id {
            return;
        }
        let text = result.and_then(|value| {
            serde_json::from_value::<GitText>(value)
                .map_err(|_| tr(cx, msg::native::git_write_failed).to_string())
        });
        self.writing = match text {
            Ok(text) => Writing::Arrived(
                field,
                match field {
                    Field::Commit => Draft {
                        title: text.commit_message(),
                        body: String::new(),
                    },
                    Field::PullRequest => Draft {
                        title: text.title,
                        body: text.body,
                    },
                },
            ),
            Err(error) => Writing::Failed(field, error),
        };
        cx.notify();
    }

    fn draft(&self, field: Field, cx: &App) -> Draft {
        match field {
            Field::Commit => Draft {
                title: self.message.read(cx).value().to_string(),
                body: String::new(),
            },
            Field::PullRequest => Draft {
                title: self.pr_title.read(cx).value().to_string(),
                body: self.pr_body.read(cx).value().to_string(),
            },
        }
    }

    fn fill(&self, field: Field, draft: &Draft, window: &mut Window, cx: &mut Context<Self>) {
        let (title, body) = (draft.title.clone(), draft.body.clone());
        match field {
            Field::Commit => self
                .message
                .update(cx, |input, cx| input.set_value(title, window, cx)),
            Field::PullRequest => {
                self.pr_title
                    .update(cx, |input, cx| input.set_value(title, window, cx));
                self.pr_body
                    .update(cx, |input, cx| input.set_value(body, window, cx));
            }
        }
    }

    /// Put arrived text into its field, stop offering an undo that would lose
    /// what was typed since, and stop writing for a base that was changed.
    pub(super) fn settle_writing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.writing {
            Writing::Arrived(field, written) => {
                let (field, written) = (*field, written.clone());
                let typed = self.draft(field, cx);
                self.fill(field, &written, window, cx);
                self.writing = if typed == Draft::default() || typed == written {
                    Writing::Idle
                } else {
                    // What the field made of it, to compare with later.
                    let written = self.draft(field, cx);
                    Writing::Replaced {
                        field,
                        typed,
                        written,
                    }
                };
            }
            Writing::Replaced { field, written, .. } if self.draft(*field, cx) != *written => {
                self.writing = Writing::Idle;
            }
            Writing::Running { field, text, .. } if self.kind(*field, cx) != *text => {
                self.stop_writing(cx);
            }
            _ => {}
        }
    }

    pub(super) fn is_writing(&self, field: Field) -> bool {
        matches!(&self.writing, Writing::Running { field: running, .. } if *running == field)
    }

    pub(super) fn is_blank(&self, field: Field, cx: &App) -> bool {
        self.draft(field, cx) == Draft::default()
    }

    /// Writes the field, or stops while it is being written.
    pub(super) fn write_button(
        &self,
        field: Field,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.can_write {
            return None;
        }
        let colors = self.colors;
        let (id, label) = match field {
            Field::Commit if !enabled => (
                "git-write-commit",
                tr(cx, msg::native::git_write_stage_first),
            ),
            Field::Commit => ("git-write-commit", tr(cx, msg::native::git_write_commit)),
            Field::PullRequest => ("git-write-pr", tr(cx, msg::native::git_write_pull_request)),
        };
        let base = div()
            .id(id)
            .role(Role::Button)
            .flex_none()
            .h(px(26.))
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(8.))
            .pr(px(11.))
            .rounded_full()
            .bg(colors.text.opacity(0.07))
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(colors.text);
        let hover = colors.text.opacity(0.12);
        let hover = move |d: StyleRefinement| d.bg(hover);
        if self.is_writing(field) {
            let stop = tr(cx, msg::common::stop);
            return Some(
                base.cursor_pointer()
                    .hover(hover)
                    .aria_label(stop.clone())
                    .child(crate::acp_catalog::spinner("git-writing", 12.))
                    .child(stop)
                    .on_click(cx.listener(|this, _, _, cx| this.stop_writing(cx)))
                    .into_any_element(),
            );
        }
        Some(
            base.aria_label(label.clone())
                .child(
                    svg()
                        .path("icons/magic-stick-3.svg")
                        .size(px(14.))
                        .text_color(crate::palette::rgb(0x89ca21)),
                )
                .child(tr(cx, msg::native::git_write))
                .tip(label)
                .map(|button| {
                    if enabled {
                        button.cursor_pointer().hover(hover).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.stop_writing(cx);
                                this.start_writing(field, cx)
                            },
                        ))
                    } else {
                        button.opacity(0.45)
                    }
                })
                .into_any_element(),
        )
    }

    /// What became of the last request, between its field and the buttons.
    pub(super) fn writing_note(&self, field: Field, cx: &mut Context<Self>) -> Option<AnyElement> {
        let line = div().px(INSET).pb(px(10.)).text_size(px(12.));
        match &self.writing {
            Writing::Failed(of, error) if *of == field => Some(
                line.text_color(self.colors.danger)
                    .child(error.clone())
                    .into_any_element(),
            ),
            Writing::Replaced { field: of, .. } if *of == field => Some(
                line.flex()
                    .gap(px(6.))
                    .text_color(self.colors.muted)
                    .child(tr(cx, msg::native::git_write_replaced))
                    .child(
                        div()
                            .id("git-write-undo")
                            .role(Role::Button)
                            .cursor_pointer()
                            .underline()
                            .text_color(self.colors.text)
                            .child(tr(cx, msg::native::undo))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if let Writing::Replaced { field, typed, .. } =
                                    std::mem::take(&mut this.writing)
                                {
                                    this.fill(field, &typed, window, cx);
                                }
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            ),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
