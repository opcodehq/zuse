//! Pull requests opened from a chat — a transcript link or a sidebar badge —
//! as tabs in the focused session's right pane, so several can sit beside
//! one conversation.

use super::*;
use crate::pull_request_detail::PullRequestDetailPage;
use zuse_protocol::presentation::intern_panel::InternPage;

pub(super) struct ChatPullRequest {
    pub(super) url: String,
    chat_id: String,
    pub(super) page: Entity<PullRequestDetailPage>,
    _subscription: Subscription,
}

impl ChatSurface {
    /// Whether a pull request opens in the focused session's pane: on the
    /// chat route, with a session (not the new-session canvas) in focus.
    pub(super) fn chat_pull_requests_available(&self) -> bool {
        matches!(self.chrome.route, Route::Chat) && !self.chat.active_chat.is_empty()
    }
}

impl Shell {
    /// The engine has only just made the chat, so its pull request waits
    /// until the chat is listed and in front.
    pub(super) fn show_pull_request_beside(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((chat, _)) = &self.pull_request_beside else {
            return;
        };
        let shown = self.chat_pull_requests_available(cx)
            && self.chat(cx).active_chat == *chat
            && self
                .conversation_state(cx)
                .read(cx)
                .selected_chat_row()
                .is_some_and(|row| row.id == *chat);
        if !shown {
            return;
        }
        if let Some((_, url)) = self.pull_request_beside.take() {
            cx.defer_in(window, move |this, window, cx| {
                let device = this.chat_pull_request_device(None, cx);
                this.open_chat_pull_request(url, device, window, cx);
            });
        }
    }

    /// Open `url` as a tab in the focused session's pane, or activate the
    /// tab that already shows it there. `device` reads it from another
    /// device's engine; `None` reads it here.
    pub(super) fn open_chat_pull_request(
        &mut self,
        url: String,
        device: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.chat_pull_requests_available(cx) {
            return;
        }
        // A coordinator chat's right side is its Intern panel: the pull
        // request opens as a tab in the panel's strip, like one linked from
        // an issue.
        if self.selected_intern(cx).is_some() {
            self.show_in_intern_panel(InternPage::PullRequest(url), cx);
            return;
        }
        let key = self.panel_key(cx);
        let existing = self.chat(cx).right_tabs.get(&key).and_then(|tabs| {
            tabs.iter().copied().find(|surface| match surface {
                RightSurface::PullRequest(id) => self
                    .chat(cx)
                    .chat_pull_requests
                    .get(id)
                    .is_some_and(|tab| tab.url == url),
                _ => false,
            })
        });
        let surface = match existing {
            Some(surface) => surface,
            None => {
                self.chat_surface
                    .update(cx, |chat, _| chat.chat.chat_pull_request_seq += 1);
                let id = self.chat(cx).chat_pull_request_seq;
                let page = cx.new(|cx| {
                    let mut page = PullRequestDetailPage::new(
                        self.conversation_state(cx),
                        url.clone(),
                        device,
                        self.pull_request_cache.clone(),
                        None,
                        window,
                        cx,
                    );
                    page.watch_in_chat(self.chat(cx).active_chat.clone(), cx);
                    page
                });
                let subscription = cx.observe(&page, |_, _, cx| cx.notify());
                self.chat_surface.update(cx, |chat, _| {
                    let chat_id = chat.chat.active_chat.clone();
                    chat.chat.chat_pull_requests.insert(
                        id,
                        ChatPullRequest {
                            url,
                            chat_id,
                            page,
                            _subscription: subscription,
                        },
                    );
                });
                let surface = RightSurface::PullRequest(id);
                self.chat_surface.update(cx, |chat, _| {
                    chat.chat.right_tabs.entry(key).or_default().push(surface)
                });
                surface
            }
        };
        self.show_right_surface(surface, cx);
    }
}

impl ChatSurface {
    pub(super) fn rebind_cloud_pr_tabs(
        &mut self,
        chat: &str,
        state: &Entity<AppState>,
        cx: &mut Context<Self>,
    ) {
        for tab in self
            .chat
            .chat_pull_requests
            .values()
            .filter(|tab| tab.chat_id == chat)
        {
            tab.page
                .update(cx, |page, cx| page.rebind_state(state.clone(), cx));
        }
    }

    /// The device a chat's pull request is read from: the one named, else
    /// the focused session's; `None` when that is this device.
    pub(super) fn chat_pull_request_device(
        &self,
        device: Option<String>,
        cx: &App,
    ) -> Option<String> {
        let conversation = self.conversation_state(cx);
        let state = conversation.read(cx);
        device
            .or_else(|| state.selected_chat_row().map(|chat| chat.device_id.clone()))
            .filter(|device| Some(device.as_str()) != state.local_device_id.as_deref())
    }

    /// The tab's title and its full name for the tooltip.
    pub(super) fn chat_pull_request_title(
        &self,
        id: u64,
        cx: &App,
    ) -> Option<(SharedString, SharedString)> {
        let page = self.chat.chat_pull_requests.get(&id)?.page.read(cx);
        let (number, title) = page.identity();
        // The tab names the pull request by number, like the sidebar's
        // pull request rows; the tooltip carries the title.
        let (label, detail) = match number {
            Some(number) => (format!("#{number}"), format!("#{number} {title}")),
            None => (title.clone(), title.clone()),
        };
        Some((label.into(), detail.into()))
    }

    pub(super) fn chat_pull_request_loading(&self, id: u64, cx: &App) -> bool {
        self.chat
            .chat_pull_requests
            .get(&id)
            .is_some_and(|tab| tab.page.read(cx).is_loading())
    }

    /// The pane's content for a pull request tab: its toolbar row, then the
    /// detail, like the Diffs surface.
    pub(super) fn render_chat_pull_request(
        &mut self,
        id: u64,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let page = self.chat.chat_pull_requests.get(&id)?.page.clone();
        let toolbar = page.update(cx, |page, cx| page.toolbar(cx));
        Some(
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(crate::surface_chrome::flowing_header().child(toolbar))
                .child(div().flex_1().min_h_0().child(page))
                .into_any_element(),
        )
    }
}

/// The window's calls into its chat area (see `Shell::with_chat`).
impl Shell {
    pub(super) fn chat_pull_request_device(
        &self,
        device: Option<String>,
        cx: &App,
    ) -> Option<String> {
        self.chat_surface
            .read(cx)
            .chat_pull_request_device(device, cx)
    }
}
