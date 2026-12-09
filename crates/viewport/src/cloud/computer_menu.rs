//! Stable action slots keep connection changes from moving destructive controls under the pointer.
use crate::shell::{BORDER, column, control, label};
use gpui::{prelude::*, *};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Terminal,
    Files,
    Previews,
    Stop,
    Sleep,
    Resume,
    Delete,
}
impl Action {
    const ALL: [Self; 7] = [
        Self::Terminal,
        Self::Files,
        Self::Previews,
        Self::Stop,
        Self::Sleep,
        Self::Resume,
        Self::Delete,
    ];
    fn id(self) -> &'static str {
        match self {
            Self::Terminal => "computer-terminal",
            Self::Files => "computer-files",
            Self::Previews => "computer-browser",
            Self::Stop => "computer-stop-agent",
            Self::Sleep => "pause-cloud-workspace",
            Self::Resume => "computer-resume",
            Self::Delete => "computer-delete",
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Terminal => "Terminal",
            Self::Files => "Files",
            Self::Previews => "Previews",
            Self::Stop => "Stop agent",
            Self::Sleep => "Sleep computer",
            Self::Resume => "Resume computer",
            Self::Delete => "Delete computer…",
        }
    }
}
#[derive(Clone, Copy)]
pub(super) struct State {
    pub tools_ready: bool,
    pub tools_reason: &'static str,
    pub stop: bool,
    pub stop_reason: &'static str,
    pub sleep: bool,
    pub resume: bool,
    pub delete: bool,
}
impl State {
    fn enabled(self, action: Action) -> bool {
        match action {
            Action::Terminal | Action::Files | Action::Previews => self.tools_ready,
            Action::Stop => self.stop,
            Action::Sleep => self.sleep,
            Action::Resume => self.resume,
            Action::Delete => self.delete,
        }
    }
    fn description(self, action: Action) -> &'static str {
        match action {
            Action::Terminal | Action::Files | Action::Previews => self.tools_reason,
            Action::Stop => self.stop_reason,
            Action::Sleep => {
                if self.sleep {
                    "Preserves the computer and pauses compute."
                } else {
                    "The computer must be connected and ready to sleep."
                }
            }
            Action::Resume => {
                if self.resume {
                    "Continue using the retained computer."
                } else {
                    "Resume is available when the computer is sleeping or stopped."
                }
            }
            Action::Delete => {
                "Deletes this computer, its retained disk, stored cloud history and recovery data; verified edit access is required."
            }
        }
    }
}
/// The product and rendered regression use this exact element tree.
pub(super) fn actions(state: State, on_action: impl Fn(Action, &mut App) + 'static) -> Div {
    let dispatch: Rc<dyn Fn(Action, &mut App)> = Rc::new(on_action);
    let button = |action: Action| {
        let enabled = state.enabled(action);
        let dispatch = dispatch.clone();
        control(action.id(), action.title())
            .debug_selector(move || action.id().into())
            .w_full()
            .flex_shrink_0()
            .aria_description(state.description(action))
            .when(!enabled, |row| row.opacity(0.45).cursor_default())
            .when(enabled, |row| {
                row.on_click(move |_, _, cx| dispatch(action, cx))
            })
    };
    column()
        .w_full()
        .gap_1()
        .flex_shrink_0()
        .children(
            [Action::Terminal, Action::Files, Action::Previews]
                .into_iter()
                .map(button),
        )
        .child(
            label(if state.tools_ready {
                " "
            } else {
                state.tools_reason
            })
            .h(px(18.))
            .px_2()
            .truncate()
            .text_size(px(11.)),
        )
        .child(div().h(px(1.)).my_1().bg(rgb(BORDER)))
        .child(button(Action::Stop))
        .child(
            label(state.stop_reason)
                .h(px(18.))
                .px_2()
                .truncate()
                .text_size(px(11.)),
        )
        .child(button(Action::Sleep))
        .child(button(Action::Resume))
        .child(div().h(px(1.)).my_1().bg(rgb(BORDER)))
        .child(button(Action::Delete))
        .child(div().h(px(1.)).my_1().bg(rgb(BORDER)))
}
