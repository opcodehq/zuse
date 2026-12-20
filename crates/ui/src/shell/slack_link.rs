//! Linking a chat to a Slack thread from a right-click menu. The chat menu
//! links the chat itself; the Intern menu links its coordinator chat (the
//! engine posts those replies under the Intern's own name and avatar).
use super::submenu::{INTERN_MENU_ROW_SLACK, SubmenuHost, Trigger};
use super::*;
use std::collections::{HashMap, HashSet};
use zuse_protocol::slack::{Channel, ChatLink};

const SLACK_SUBMENU_WIDTH: f32 = 264.0;

/// What the engine reported for one chat.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct LinkState {
    pub(super) link: Option<ChatLink>,
    /// All linked channels for a cloud Intern (one for a desktop chat).
    pub(super) links: Vec<ChatLink>,
    /// False until Slack is connected in Settings → Cloud.
    pub(super) connected: bool,
}

/// The short status shown at the end of a menu's Slack row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SlackStatus {
    On,
    Off,
    NotLinked,
}

/// Nothing while the link is unknown (loading or failed).
pub(super) fn slack_status(state: Option<&Loadable<LinkState>>) -> Option<SlackStatus> {
    match &state?.ready()?.link {
        Some(link) if link.sync => Some(SlackStatus::On),
        Some(_) => Some(SlackStatus::Off),
        None => Some(SlackStatus::NotLinked),
    }
}

pub(super) fn parse_link_state(data: &serde_json::Value) -> Result<LinkState, String> {
    let link: Option<ChatLink> =
        serde_json::from_value(data.get("link").cloned().unwrap_or_default())
            .map_err(|e| e.to_string())?;
    let mut links: Vec<ChatLink> = data
        .get("links")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    if links.is_empty()
        && let Some(one) = link.clone()
    {
        links.push(one);
    }
    let connected = !links.is_empty() || data["connected"].as_bool().unwrap_or(false);
    Ok(LinkState {
        link: link.or_else(|| links.first().cloned()),
        links,
        connected,
    })
}

/// Channels matching a search, best matches first. A leading `#` is ignored.
pub(super) fn filter_channels(query: &str, channels: &[Channel]) -> Vec<usize> {
    let query = query.trim().trim_start_matches('#');
    let names: Vec<&str> = channels.iter().map(|c| c.name.as_str()).collect();
    popover::filter_indices(query, &names)
}

/// Team names only help when channels come from more than one workspace.
fn spans_teams(channels: &[Channel]) -> bool {
    channels
        .iter()
        .map(|c| c.team_id.as_str())
        .collect::<HashSet<_>>()
        .len()
        > 1
}

/// Session cache of chat links and channels, refreshed each time a menu opens.
#[derive(Default)]
pub(super) struct SlackLinks {
    links: HashMap<String, Loadable<LinkState>>,
    /// Chats whose link was requested since their menu last opened.
    fresh: HashSet<String>,
    link_tasks: HashMap<String, Task<()>>,
    channels: Loadable<Vec<Channel>>,
    channels_fresh: bool,
    channels_task: Option<Task<()>>,
    /// The chat a link/sync/unlink change is in flight for.
    busy: Option<String>,
    mutation: Option<Task<()>>,
    search: Option<(Entity<ComposerInput>, Subscription)>,
    scroll: gpui::ScrollHandle,
    /// The computer whose chat the open menu is for; its engine answers.
    /// `None` is this computer.
    pub(super) computer: Option<String>,
}

impl SlackLinks {
    /// Point Slack requests at `computer`'s engine, the one holding the
    /// chat whose menu is open.
    pub(super) fn set_computer(&mut self, computer: &str) {
        let computer = (computer != crate::computers::LOCAL).then(|| computer.to_owned());
        if self.computer != computer {
            self.computer = computer;
            // Another engine may know other channels.
            self.channels_fresh = false;
            self.channels = Loadable::Idle;
        }
    }

    /// Keep what was loaded so the next menu shows it at once, but reload it.
    pub(super) fn menu_closed(&mut self) {
        self.fresh.clear();
        self.channels_fresh = false;
        self.search = None;
    }
}

impl Shell {
    /// A menu's Slack row: the chat's link status, and the Slack submenu.
    pub(super) fn render_slack_trigger(
        &mut self,
        host: SubmenuHost,
        chat_id: &str,
        open: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.ensure_slack_link(chat_id, cx);
        let status = slack_status(self.slack_links.links.get(chat_id)).map(|status| {
            SharedString::from(match status {
                SlackStatus::On => tr(cx, msg::shell::slack_link_status_on),
                SlackStatus::Off => tr(cx, msg::shell::slack_link_status_off),
                SlackStatus::NotLinked => tr(cx, msg::shell::slack_link_status_not_linked),
            })
        });
        let submenu = open.then(|| self.render_slack_submenu(host, chat_id, theme, cx));
        let key = match host {
            SubmenuHost::Chat => CHAT_MENU_ROW_SLACK,
            SubmenuHost::Intern => INTERN_MENU_ROW_SLACK,
        };
        let id = match host {
            SubmenuHost::Chat => "chat-menu-slack",
            SubmenuHost::Intern => "intern-menu-slack",
        };
        self.render_submenu_trigger(
            Trigger {
                host,
                key,
                id,
                chat_id: chat_id.to_owned(),
                glyph: icons::CHAT_ROUND_LINE,
                label: tr(cx, msg::shell::slack_link_row).into(),
                status,
                open,
                width: SLACK_SUBMENU_WIDTH,
                on_pin: Some(Shell::focus_slack_search),
            },
            submenu,
            theme,
            cx,
        )
    }

    fn spawn_link_rpc(
        &mut self,
        method: &'static str,
        params: serde_json::Value,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, Result<serde_json::Value, String>, &mut Context<Self>) + 'static,
    ) -> Task<()> {
        let unavailable = tr(cx, msg::shell::slack_link_unavailable);
        self.spawn_intern_link_rpc(method, params, unavailable, cx, apply)
    }

    /// Load `chat_id`'s link once per menu opening.
    fn ensure_slack_link(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        if chat_id.is_empty() || !self.slack_links.fresh.insert(chat_id.to_owned()) {
            return;
        }
        let entry = self
            .slack_links
            .links
            .entry(chat_id.to_owned())
            .or_default();
        if entry.ready().is_none() {
            *entry = Loadable::Loading;
        }
        let id = chat_id.to_owned();
        let task = self.spawn_link_rpc(
            methods::SLACK_CHAT_LINK,
            serde_json::json!({ "chatId": chat_id }),
            cx,
            move |this, result, _| {
                this.slack_links.link_tasks.remove(&id);
                let next = match result.and_then(|data| parse_link_state(&data)) {
                    Ok(state) => Loadable::Ready(state),
                    // A refresh failing keeps what is already shown.
                    Err(_)
                        if this
                            .slack_links
                            .links
                            .get(&id)
                            .is_some_and(|s| s.ready().is_some()) =>
                    {
                        return;
                    }
                    Err(error) => Loadable::Error(error),
                };
                this.slack_links.links.insert(id, next);
            },
        );
        self.slack_links.link_tasks.insert(chat_id.to_owned(), task);
    }

    /// Load the channels a chat can be linked to, once per menu opening.
    fn ensure_slack_channels(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.slack_links.channels_fresh, true) {
            return;
        }
        if self.slack_links.channels.ready().is_none() {
            self.slack_links.channels = Loadable::Loading;
        }
        let task = self.spawn_link_rpc(
            methods::SLACK_CHANNELS,
            serde_json::json!({}),
            cx,
            |this, result, _| {
                this.slack_links.channels_task = None;
                let parsed = result.and_then(|data| {
                    serde_json::from_value::<Vec<Channel>>(data["channels"].clone())
                        .map_err(|e| e.to_string())
                });
                match parsed {
                    Ok(channels) => this.slack_links.channels = Loadable::Ready(channels),
                    Err(_) if this.slack_links.channels.ready().is_some() => {}
                    Err(error) => this.slack_links.channels = Loadable::Error(error),
                }
            },
        );
        self.slack_links.channels_task = Some(task);
    }

    /// Link, toggle or unlink; the response replaces the chat's link.
    fn change_slack_link(
        &mut self,
        chat_id: &str,
        method: &'static str,
        params: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        if self.slack_links.busy.is_some() {
            return;
        }
        self.slack_links.busy = Some(chat_id.to_owned());
        let id = chat_id.to_owned();
        let task = self.spawn_link_rpc(method, params, cx, move |this, result, cx| {
            this.slack_links.busy = None;
            this.slack_links.mutation = None;
            let next = result.and_then(|data| {
                if data.get("links").is_some() {
                    parse_link_state(&data)
                } else if method == methods::SLACK_CHAT_LINK_REMOVE {
                    Ok(LinkState {
                        link: None,
                        links: Vec::new(),
                        connected: true,
                    })
                } else {
                    let link = serde_json::from_value::<ChatLink>(data["link"].clone())
                        .map_err(|e| e.to_string())?;
                    Ok(LinkState {
                        links: vec![link.clone()],
                        link: Some(link),
                        connected: true,
                    })
                }
            });
            match next {
                Ok(state) => {
                    this.slack_links.links.insert(id, Loadable::Ready(state));
                }
                Err(error) => this.show_notice(crate::toast::ToastKind::Error, error, cx),
            }
        });
        self.slack_links.mutation = Some(task);
        cx.notify();
    }

    fn slack_search(&mut self, cx: &mut Context<Self>) -> Entity<ComposerInput> {
        if let Some((search, _)) = &self.slack_links.search {
            return search.clone();
        }
        let placeholder = tr(cx, msg::shell::slack_link_search_placeholder);
        // "PaletteSearch": only text-editing keys bind inside the input.
        let search = cx.new(|cx| ComposerInput::with_context(placeholder, "PaletteSearch", cx));
        let events = cx.subscribe(&search, |_, _, event: &ComposerInputEvent, cx| {
            if matches!(event, ComposerInputEvent::Edited) {
                cx.notify();
            }
        });
        self.slack_links.search = Some((search.clone(), events));
        search
    }

    /// Clicking the Slack row of an unlinked chat puts the caret in the search.
    fn focus_slack_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chat_id = match self.chat_menu.as_open() {
            Some(menu) if self.open_submenu_key(SubmenuHost::Chat).is_some() => {
                Some(menu.chat_id.clone())
            }
            _ => self
                .intern_ui
                .menu
                .as_open()
                .and_then(|(computer, intern_id, _)| {
                    self.row_computer(computer, cx)?
                        .source
                        .read(cx)
                        .interns
                        .iter()
                        .find(|z| &z.id == intern_id)
                        .map(|z| z.coordinator_chat_id.clone())
                }),
        };
        let picking = chat_id
            .and_then(|id| self.slack_links.links.get(&id))
            .and_then(|state| state.ready())
            .is_some_and(|state| state.connected && state.link.is_none());
        if picking {
            let handle = self.slack_search(cx).read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
    }

    /// The Slack submenu's card for `chat_id`.
    fn render_slack_submenu(
        &mut self,
        host: SubmenuHost,
        chat_id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = |text: String| {
            div()
                .px(px(8.0))
                .py(px(6.0))
                .text_size(crate::typography::text_sm())
                .text_color(theme.text_muted)
                .child(SharedString::from(text))
        };
        let settings_row = popover::menu_row(theme, false, format!("slack-settings-{chat_id}"))
            .id("slack-link-settings")
            .child(
                icon(icons::SETTINGS)
                    .size(px(16.0))
                    .text_color(theme.text_muted),
            )
            .child(tr(cx, msg::shell::slack_link_settings))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.close_submenu_host(host, cx);
                this.open_settings(SettingsSection::Cloud, cx);
            }));
        let busy = self.slack_links.busy.as_deref() == Some(chat_id);
        let state = self
            .slack_links
            .links
            .get(chat_id)
            .cloned()
            .unwrap_or_default();
        let mut card = popover::popover_card(theme)
            .w(px(SLACK_SUBMENU_WIDTH))
            .relative()
            .flex()
            .flex_col()
            .gap(px(2.0))
            // Working inside the submenu (the search field) keeps it open.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, _| this.submenu(host).pinned = true),
            );
        card = match state {
            Loadable::Idle | Loadable::Loading => {
                card.child(muted(tr(cx, msg::shell::slack_link_loading)))
            }
            Loadable::Error(error) => card
                .child(muted(error))
                .child(popover::menu_separator())
                .child(settings_row),
            Loadable::Ready(LinkState {
                link: Some(link),
                links,
                ..
            }) if link.thread_ts.is_empty() => {
                // Cloud Interns can bind to multiple Slack channels. Show the
                // linked ones with per-channel unlink, plus the picker to add more.
                self.ensure_slack_channels(cx);
                let search = self.slack_search(cx);
                let query = search.read(cx).text().to_owned();
                let list = self.render_slack_channels(chat_id, &query, busy, theme, cx);
                let mut card = card;
                for linked in links {
                    let unlink_id = chat_id.to_owned();
                    let ch_id = linked.channel_id.clone();
                    let label = format!("#{}", linked.channel_name);
                    card = card.child(
                        popover::menu_row(
                            theme,
                            false,
                            format!("slack-unlink-{chat_id}-{}", linked.channel_id),
                        )
                        .id(SharedString::from(format!(
                            "slack-link-unlink-{}",
                            linked.channel_id
                        )))
                        .opacity(if busy { 0.5 } else { 1.0 })
                        .child(div().flex_1().truncate().child(label))
                        .child(
                            icon(icons::CLOSE_CIRCLE)
                                .size(px(14.0))
                                .text_color(theme.text_muted),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.change_slack_link(
                                &unlink_id,
                                methods::SLACK_CHAT_LINK_REMOVE,
                                serde_json::json!({
                                    "chatId": unlink_id,
                                    "channelId": ch_id,
                                }),
                                cx,
                            );
                        })),
                    );
                }
                card.child(popover::menu_separator())
                    .child(popover::search_input_frame(
                        theme,
                        search.into_any_element(),
                    ))
                    .child(list)
                    .child(popover::menu_separator())
                    .child(settings_row)
            }
            Loadable::Ready(LinkState {
                link: Some(link), ..
            }) => {
                let heading = tr(cx, |l| {
                    msg::shell::slack_link_linked_heading(
                        l,
                        link.channel_name.clone(),
                        link.team_name.clone(),
                    )
                });
                let label = tr(cx, msg::shell::slack_link_sync);
                let sync = link.sync;
                let toggle_id = chat_id.to_owned();
                let unlink_id = chat_id.to_owned();
                let toggle = popover::menu_row(theme, false, format!("slack-sync-{chat_id}"))
                    .id("slack-link-sync")
                    .role(gpui::Role::Switch)
                    .aria_label(SharedString::from(label.clone()))
                    .aria_toggled(if sync {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .opacity(if busy { 0.5 } else { 1.0 })
                    .child(div().flex_1().child(label))
                    .child(crate::settings::widgets::toggle_switch(
                        theme,
                        sync,
                        format!("slack-sync-switch-{chat_id}"),
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change_slack_link(
                            &toggle_id,
                            methods::SLACK_CHAT_LINK_UPDATE,
                            serde_json::json!({ "chatId": toggle_id, "sync": !sync }),
                            cx,
                        );
                    }));
                let open_thread = link.permalink.clone().map(|url| {
                    popover::menu_row(theme, false, format!("slack-open-{chat_id}"))
                        .id("slack-link-open")
                        .child(
                            icon(icons::ARROW_UP_RIGHT)
                                .size(px(16.0))
                                .text_color(theme.text_muted),
                        )
                        .child(tr(cx, msg::shell::slack_link_open_thread))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.close_submenu_host(host, cx);
                            cx.open_url(&url);
                        }))
                });
                let unlink = popover::menu_row(theme, false, format!("slack-unlink-{chat_id}"))
                    .id("slack-link-unlink")
                    .opacity(if busy { 0.5 } else { 1.0 })
                    .child(
                        icon(icons::CLOSE_CIRCLE)
                            .size(px(16.0))
                            .text_color(theme.text_muted),
                    )
                    .child(tr(cx, msg::shell::slack_link_unlink))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change_slack_link(
                            &unlink_id,
                            methods::SLACK_CHAT_LINK_REMOVE,
                            serde_json::json!({ "chatId": unlink_id }),
                            cx,
                        );
                    }));
                card.child(popover::menu_heading(theme, &heading))
                    .when(!link.thread_ts.is_empty(), |card| card.child(toggle))
                    .children(open_thread)
                    .child(unlink)
                    .child(popover::menu_separator())
                    .child(settings_row)
            }
            Loadable::Ready(LinkState {
                connected: false, ..
            }) => card.child(
                popover::menu_row(theme, false, format!("slack-connect-{chat_id}"))
                    .id("slack-link-connect")
                    .child(
                        icon(icons::SETTINGS)
                            .size(px(16.0))
                            .text_color(theme.text_muted),
                    )
                    .child(tr(cx, msg::shell::slack_link_connect))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_submenu_host(host, cx);
                        this.open_settings(SettingsSection::Cloud, cx);
                    })),
            ),
            Loadable::Ready(_) => {
                self.ensure_slack_channels(cx);
                let search = self.slack_search(cx);
                let query = search.read(cx).text().to_owned();
                let list = self.render_slack_channels(chat_id, &query, busy, theme, cx);
                // The search row mounts first: it bleeds to the card's edges.
                card.child(popover::search_input_frame(
                    theme,
                    search.into_any_element(),
                ))
                .child(popover::menu_heading(
                    theme,
                    &tr(cx, msg::shell::slack_link_heading),
                ))
                .child(list)
                .child(popover::menu_separator())
                .child(settings_row)
            }
        };
        let entity = cx.entity().downgrade();
        card.child(
            gpui::canvas(
                move |bounds, _, cx| {
                    let _ = entity.update(cx, |this, _| this.submenu(host).bounds = Some(bounds));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .into_any_element()
    }

    fn render_slack_channels(
        &mut self,
        chat_id: &str,
        query: &str,
        busy: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = |text: String| {
            div()
                .px(px(8.0))
                .py(px(6.0))
                .text_size(crate::typography::text_sm())
                .text_color(theme.text_muted)
                .child(SharedString::from(text))
                .into_any_element()
        };
        let channels = match &self.slack_links.channels {
            Loadable::Idle | Loadable::Loading => {
                return muted(tr(cx, msg::shell::slack_link_loading));
            }
            Loadable::Error(error) => return muted(error.clone()),
            Loadable::Ready(channels) => channels.clone(),
        };
        let rows = filter_channels(query, &channels);
        if rows.is_empty() {
            return muted(if channels.is_empty() {
                tr(cx, msg::shell::slack_link_no_channels)
            } else {
                tr(cx, msg::shell::slack_link_no_matching_channels)
            });
        }
        let teams = spans_teams(&channels);
        let private = tr(cx, msg::shell::slack_link_private);
        let scroll = self.slack_links.scroll.clone();
        let list = popover::menu_scroll_list("slack-channel-list", &scroll)
            .flex()
            .flex_col()
            .gap(px(2.0))
            .max_h(px(240.0))
            .children(rows.into_iter().map(|ix| {
                let channel = channels[ix].clone();
                let trailing = match (teams, channel.private) {
                    (true, true) => Some(format!("{} · {private}", channel.team_name)),
                    (true, false) => Some(channel.team_name.clone()),
                    (false, true) => Some(private.clone()),
                    (false, false) => None,
                };
                let name = channel.name.clone();
                let link_id = chat_id.to_owned();
                popover::menu_row(
                    theme,
                    false,
                    format!("slack-channel-{}-{}", channel.team_id, channel.channel_id),
                )
                .id(SharedString::from(format!(
                    "slack-channel-{}-{}",
                    channel.team_id, channel.channel_id
                )))
                .gap(px(6.0))
                .opacity(if busy { 0.5 } else { 1.0 })
                .child(div().flex_none().text_color(theme.text_muted).child("#"))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(name)),
                )
                .when_some(trailing, |row, trailing| {
                    row.child(
                        div()
                            .flex_none()
                            .max_w(px(110.0))
                            .truncate()
                            .text_size(crate::typography::text_xs())
                            .text_color(theme.text_muted)
                            .child(SharedString::from(trailing)),
                    )
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.change_slack_link(
                        &link_id,
                        methods::SLACK_CHAT_LINK_CREATE,
                        serde_json::json!({
                            "chatId": link_id,
                            "teamId": channel.team_id,
                            "channelId": channel.channel_id,
                        }),
                        cx,
                    );
                }))
            }));
        popover::menu_scroll_host("slack-channel-list-host")
            .child(list)
            .into_any_element()
    }
}
