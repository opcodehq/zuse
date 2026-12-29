//! The pull request sheet: where it goes, its title and description, and the
//! button that opens it.
use super::*;

impl GitControls {
    pub(super) fn open_pull_request_form(&mut self, cx: &mut Context<Self>) {
        self.menu_open = false;
        self.branch_form = None;
        self.creating_pr = true;
        self.draft_pr = self.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot.open_as == zuse_protocol::pull_request_settings::PullRequestOpenAs::Draft
        });
        cx.notify();
    }

    pub(super) fn pull_request_sheet(
        &self,
        snapshot: &GitWorkspace,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let focused = self.pr_title.focus_handle(cx).is_focused(window)
            || self.pr_body.focus_handle(cx).is_focused(window);
        self.card(focused)
            .child(self.route(&snapshot.branch, cx))
            .when(self.pr_show_repository, |sheet| {
                sheet
                    .child(self.divider())
                    .child(self.route_row().child(privacy::editor(&self.pr_repository)))
            })
            .child(self.divider())
            .child(
                self.prose(Field::PullRequest, 1, privacy::editor(&self.pr_title), cx)
                    .pt(px(12.))
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(
                self.prose(Field::PullRequest, 3, privacy::editor(&self.pr_body), cx)
                    .pt(px(6.))
                    .pb(px(10.)),
            )
            .children(self.writing_note(Field::PullRequest, cx))
            .child(self.divider())
            .child(
                self.action_row()
                    .pt(px(6.))
                    .children(self.write_button(Field::PullRequest, true, cx))
                    .child(div().flex_1())
                    .child(self.draft_switch(cx))
                    .child(
                        self.quiet_button("git-create-pr-cancel", tr(cx, msg::common::cancel))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.pending.is_none() {
                                    this.creating_pr = false;
                                    this.stop_writing(cx);
                                }
                            })),
                    )
                    .child(self.create_button(cx)),
            )
    }

    fn route_row(&self) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(36.))
            .px(INSET)
            .min_w_0()
            .text_size(px(12.))
    }

    /// `branch → base`, with the base as a field.
    fn route(&self, branch: &str, cx: &mut Context<Self>) -> Div {
        let icon = |path: &'static str| {
            svg()
                .path(path)
                .flex_none()
                .size(px(13.))
                .text_color(self.colors.muted)
        };
        self.route_row()
            .child(icon("icons/git-lane-branch.svg"))
            .child(
                div()
                    .min_w_0()
                    .max_w(relative(0.45))
                    .truncate()
                    .child(SensitiveText::new(branch.to_owned())),
            )
            .child(icon("icons/arrow-right.svg"))
            .child(
                div()
                    .flex_1()
                    .min_w(px(80.))
                    .child(privacy::editor(&self.pr_base)),
            )
            .when(!self.pr_show_repository, |row| {
                let color = self.colors.text;
                row.child(
                    div()
                        .id("git-create-pr-repository")
                        .role(Role::Button)
                        .flex_none()
                        .cursor_pointer()
                        .text_size(px(11.))
                        .text_color(self.colors.muted)
                        .hover(move |link| link.text_color(color))
                        .child(tr(cx, msg::native::git_other_repository))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pr_show_repository = true;
                            cx.notify();
                        })),
                )
            })
    }

    fn draft_switch(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .mr(px(4.))
            .text_size(px(12.))
            .text_color(self.colors.muted)
            .child(
                crate::settings_style::toggle("git-create-pr-draft", self.draft_pr, "Draft")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.pending.is_none() {
                            this.draft_pr = !this.draft_pr;
                            cx.notify();
                        }
                    })),
            )
            .child(tr(cx, msg::projects::pr_pane_draft))
    }

    fn create_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let label = if self.pending.is_some() {
            tr(cx, msg::projects::github_creating)
        } else {
            tr(cx, msg::native::git_create)
        };
        let ready = !self.pr_title.read(cx).value().trim().is_empty();
        self.submit_button(
            "git-create-pr-submit",
            label,
            ready,
            |this, cx| {
                let (title, body, base, repository, draft) = this.pr_draft(cx);
                let (base, repository) = (base.trim().to_owned(), repository.trim().to_owned());
                let operation = GitOperation::CreatePullRequest {
                    title,
                    body,
                    base,
                    base_repository: (!repository.is_empty()).then_some(repository),
                    draft,
                };
                this.send(Some(operation), cx);
            },
            cx,
        )
    }
}
