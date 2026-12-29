//! What is about to be committed: the changed files, the message and Commit,
//! on one card.
use super::*;
use zuse_i18n::messages::native as text;

const ROW: Pixels = px(28.);
/// Files shown before the list scrolls.
const VISIBLE: usize = 7;

/// How much of a file, or of all of them, is staged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Staged {
    All,
    Some,
    None,
}

impl GitControls {
    pub(super) fn commit_card(
        &self,
        snapshot: &GitWorkspace,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let total = snapshot.files.len();
        let staged = self.staged().len();
        let ready = staged > 0 && !self.message.read(cx).value().trim().is_empty();
        let label = match staged {
            0 => tr(cx, msg::projects::diff_pane_commit),
            count => tr(cx, |l| text::git_commit_files_plural(l, count)),
        };
        let commit = if ready {
            self.primary_button("git-commit", label)
                .on_click(cx.listener(|this, _, _, cx| {
                    let message = this.message.read(cx).value().to_string();
                    this.send(Some(GitOperation::Commit { message }), cx);
                }))
        } else {
            self.button("git-commit", label).opacity(0.45)
        };
        self.card(self.message.focus_handle(cx).is_focused(window))
            .child(self.stage_all(total, cx))
            .child(
                uniform_list("git-changed-files", total, cx.processor(Self::files))
                    .mx(px(4.))
                    .h(ROW * total.min(VISIBLE) as f32)
                    .track_scroll(&self.scroll),
            )
            .child(self.divider().mt(px(6.)))
            .child(
                self.prose(Field::Commit, 2, privacy::editor(&self.message), cx)
                    .py(px(10.)),
            )
            .children(self.writing_note(Field::Commit, cx))
            .child(
                self.action_row()
                    .children(self.write_button(Field::Commit, staged > 0, cx))
                    .child(div().flex_1())
                    .child(commit),
            )
    }

    fn stage_all(&self, total: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let (staged, unstaged) = (self.staged(), self.unstaged());
        let count = staged.len();
        let state = match (staged.is_empty(), unstaged.is_empty()) {
            (_, true) => Staged::All,
            (true, false) => Staged::None,
            (false, false) => Staged::Some,
        };
        div()
            .id("git-stage-all")
            .role(Role::CheckBox)
            .aria_label("Stage all changes")
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(36.))
            .px(INSET)
            .cursor_pointer()
            .child(self.checkbox(state))
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr(cx, |l| text::git_changes_plural(l, total))),
            )
            .child(div().flex_1())
            .when(count > 0, |row| {
                row.child(
                    div()
                        .text_size(px(11.))
                        .text_color(self.colors.muted)
                        .child(tr(cx, |l| text::git_staged(l, count.to_string()))),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                let operation = if unstaged.is_empty() {
                    GitOperation::Unstage {
                        paths: staged.clone(),
                    }
                } else {
                    GitOperation::Stage {
                        paths: unstaged.clone(),
                    }
                };
                this.send(Some(operation), cx);
            }))
    }

    fn files(
        &mut self,
        range: std::ops::Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(snapshot) = &self.snapshot else {
            return vec![];
        };
        range
            .filter_map(|index| Some((index, snapshot.files.get(index)?.clone())))
            .map(|(index, file)| {
                let staged = !matches!(
                    file.index,
                    GitFileState::Unchanged | GitFileState::Untracked
                );
                let work = file.worktree != GitFileState::Unchanged;
                let state = match (staged, work) {
                    (true, false) => Staged::All,
                    (true, true) => Staged::Some,
                    (false, _) => Staged::None,
                };
                let (letter, color) =
                    self.change_mark(if work { file.worktree } else { file.index });
                let path = file.path;
                let (dir, name) = path.rsplit_once('/').unwrap_or(("", &path));
                let hover = self.colors.text.opacity(0.05);
                div()
                    .id(("git-file", index))
                    .role(Role::CheckBox)
                    .aria_label(path.clone())
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .w_full()
                    .h(ROW)
                    .px(INSET - px(4.))
                    .min_w_0()
                    .rounded(px(7.))
                    .cursor_pointer()
                    .hover(move |row| row.bg(hover))
                    .child(self.checkbox(state))
                    .child(
                        div()
                            .flex_none()
                            .max_w(relative(0.7))
                            .truncate()
                            .text_size(px(12.))
                            .child(SensitiveText::new(name.to_owned())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(self.colors.muted.opacity(0.8))
                            .child(SensitiveText::new(dir.to_owned())),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(12.))
                            .text_center()
                            .text_size(px(11.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color)
                            .child(letter),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let paths = vec![path.clone()];
                        // A partly staged file stages the rest first.
                        let operation = if work {
                            GitOperation::Stage { paths }
                        } else {
                            GitOperation::Unstage { paths }
                        };
                        this.send(Some(operation), cx)
                    }))
                    .into_any_element()
            })
            .collect()
    }

    fn change_mark(&self, state: GitFileState) -> (&'static str, Hsla) {
        let added = crate::palette::rgb(0x8ccca4).into();
        let changed = crate::palette::tone(rgb(0xd9b36c).into(), rgb(0x8a6116).into());
        match state {
            GitFileState::Added => ("A", added),
            GitFileState::Untracked => ("U", added),
            GitFileState::Copied => ("C", added),
            GitFileState::Modified => ("M", changed),
            GitFileState::Renamed => ("R", changed),
            GitFileState::TypeChanged => ("T", changed),
            GitFileState::Deleted => ("D", self.colors.danger),
            GitFileState::Unmerged => ("!", self.colors.danger),
            GitFileState::Unchanged => ("", self.colors.muted),
        }
    }

    fn checkbox(&self, staged: Staged) -> Div {
        let colors = self.colors;
        let filled = staged != Staged::None;
        div()
            .flex_none()
            .size(px(14.))
            .rounded(px(4.))
            .border_1()
            .border_color(if filled {
                colors.text
            } else {
                colors.muted.opacity(0.7)
            })
            .when(filled, |d| d.bg(colors.text))
            .flex()
            .items_center()
            .justify_center()
            .when(staged == Staged::All, |d| {
                d.child(
                    svg()
                        .path("icons/check.svg")
                        .size(px(10.))
                        .text_color(colors.background),
                )
            })
            .when(staged == Staged::Some, |d| {
                d.child(
                    div()
                        .w(px(7.))
                        .h(px(2.))
                        .rounded(px(1.))
                        .bg(colors.background),
                )
            })
    }
}
