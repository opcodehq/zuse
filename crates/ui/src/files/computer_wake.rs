//! A file tab on a cloud computer whose tools are not connected. The tab
//! opens at once and asks the chat's conversation for the computer: a
//! sleeping computer is woken (the same wake a message's files use), a
//! running one just has its connection opened. The file is read as soon as
//! the connection is there, whatever brought it up. A request that fails,
//! or is never answered, ends in an inline error with a retry within
//! [`WAKE_TIMEOUT`]; closing the tab drops its wait.
use super::FilesSurface;
use crate::localization::message as tr;
use crate::theme::Theme;
use gpui::{AnyElement, App, ClickEvent, Context, SharedString, Task, Window, div, prelude::*, px};
use std::time::Duration;
use zuse_i18n::messages as msg;
use zuse_viewport::privacy::SensitiveText;

/// How long a tab waits for the computer before offering a retry. A
/// computer normally starts well inside this; the bound keeps a lost wake
/// from leaving the tab waiting forever.
pub(super) const WAKE_TIMEOUT: Duration = Duration::from_secs(180);

/// One wait for the computer, from the first request until the file shows,
/// the wait fails, or Retry starts a new one.
#[derive(Default)]
pub(super) struct ComputerWake {
    /// This tab asked for the computer and has not shown its file yet.
    requested: bool,
    /// The wait outlasted [`WAKE_TIMEOUT`].
    timed_out: bool,
    /// Ends the wait at [`WAKE_TIMEOUT`]. Set once per wait: asking again
    /// (a connection that dropped and is reopening) never extends it.
    timeout: Option<Task<()>>,
}

/// What a file tab shows in place of its file while it waits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WakeView {
    /// The computer is asleep and is being woken.
    Waking,
    /// The computer is up; the file is being read (or its connection
    /// opened first).
    Loading,
    Failed(SharedString),
}

impl FilesSurface {
    /// An editor tab whose cloud computer's tools are not connected, so it
    /// cannot read its file yet. A tab already holding its document
    /// (perhaps with unsaved edits) keeps showing it meanwhile.
    pub(super) fn awaiting_computer(&self, cx: &App) -> bool {
        self.presentation.is_editor()
            && !self.preview.has_active()
            && self.state.read(cx).cloud_computer_asleep()
    }

    /// Ask for the computer once per wait, and bound the wait.
    pub(super) fn request_computer_wake(&mut self, cx: &mut Context<Self>) {
        // One request per wait; a wait that ran out waits for Retry.
        if self.computer_wake.requested || self.computer_wake.timed_out {
            return;
        }
        self.start_computer_wait(cx);
        self.state
            .update(cx, |state, cx| state.request_cloud_wake(cx));
        cx.notify();
    }

    /// Start the wait's deadline. Whatever happens on the computer's side,
    /// the tab ends in its file or an error with Retry by then.
    fn start_computer_wait(&mut self, cx: &mut Context<Self>) {
        self.computer_wake.requested = true;
        self.computer_wake.timeout = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(WAKE_TIMEOUT).await;
            let _ = this.update(cx, |this, cx| this.computer_wait_expired(cx));
        }));
    }

    fn computer_wait_expired(&mut self, cx: &mut Context<Self>) {
        self.computer_wake.timeout = None;
        if self.preview.has_active() {
            self.computer_wake = ComputerWake::default();
            return;
        }
        self.computer_wake.requested = false;
        self.computer_wake.timed_out = true;
        cx.notify();
    }

    /// The state changed: as soon as the computer's tools are connected,
    /// read the file. This follows the connection itself, so a computer
    /// that was already up (no wake to report) is read the same way.
    pub(super) fn observe_computer_wake(&mut self, cx: &mut Context<Self>) {
        if !self.computer_wake.requested {
            return;
        }
        if !self.preview.has_active() && !self.awaiting_computer(cx) {
            self.ensure_loaded(cx);
        }
        if self.preview.has_active() {
            // The file is open; its own view takes it from here.
            self.computer_wake = ComputerWake::default();
        }
        cx.notify();
    }

    /// Retry from the inline error: start a new wait, or read again if the
    /// computer is already connected.
    pub(crate) fn retry_computer_wake(&mut self, cx: &mut Context<Self>) {
        self.computer_wake = ComputerWake::default();
        if self.awaiting_computer(cx) {
            self.request_computer_wake(cx);
        } else {
            self.ensure_loaded(cx);
            if !self.preview.has_active() {
                // Connected but not readable yet (the chat's files are
                // still arriving): this wait is bounded too.
                self.start_computer_wait(cx);
            }
        }
        cx.notify();
    }

    /// What stands in for the file while it waits on the computer, if
    /// anything.
    pub(crate) fn wake_view(&self, cx: &App) -> Option<WakeView> {
        if !self.presentation.is_editor() || self.preview.has_active() {
            return None;
        }
        let awaiting = self.awaiting_computer(cx);
        let waiting = self.computer_wake.requested || self.computer_wake.timed_out;
        if !awaiting && !waiting {
            return None;
        }
        let state = self.state.read(cx);
        let online = state.cloud_computer.online();
        if self.computer_wake.timed_out {
            return Some(WakeView::Failed(if awaiting && !online {
                "The computer is taking too long to wake.".into()
            } else if awaiting {
                "Couldn't reach the computer.".into()
            } else {
                "Couldn't open this file.".into()
            }));
        }
        if awaiting && let Some(failure) = state.cloud_computer.failure.clone() {
            return Some(WakeView::Failed(failure));
        }
        // A computer that is up is never shown as waking.
        Some(if awaiting && !online {
            WakeView::Waking
        } else {
            WakeView::Loading
        })
    }

    pub(super) fn render_wake_view(
        &mut self,
        view: WakeView,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match view {
            WakeView::Waking => {
                loading_state("files-waking-computer", "Waking the computer…", theme)
            }
            WakeView::Loading => loading_state("files-waking-loading", "Loading file…", theme),
            WakeView::Failed(message) => retry_state(
                "files-wake-retry",
                message,
                tr(cx, msg::chat::attempts_retry),
                theme,
                cx.listener(|this, _, _, cx| this.retry_computer_wake(cx)),
            ),
        }
    }
}

/// A quiet centered loader with a one-line caption.
pub(super) fn loading_state(id: &'static str, caption: &'static str, theme: &Theme) -> AnyElement {
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .flex_1()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .child(crate::loaders::retro_loader(id, 14.0, theme.loader_glyph()))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child(caption),
        )
        .into_any_element()
}

/// A quiet centered error with a retry button.
pub(super) fn retry_state(
    id: &'static str,
    message: impl Into<SharedString>,
    label: impl Into<SharedString>,
    theme: &Theme,
    on_retry: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let label: SharedString = label.into();
    div()
        .flex_1()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .px(px(28.0))
        .child(
            div()
                .text_center()
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child(SensitiveText::new(message)),
        )
        .child(
            crate::popover::btn_primary(theme, &label)
                .id(id)
                .debug_selector(move || id.to_owned())
                .cursor_pointer()
                .on_click(on_retry),
        )
        .into_any_element()
}
