//! Installed plugin settings and the separate discovery page.
use super::*;
use crate::localization::message as tr;
use crate::{
    assets::icon,
    plugin_catalog as catalog, settings_style as s,
    shell::{BG, BORDER, MUTED, TEXT, column, control, icon_button, row},
};
use zuse_i18n::messages as msg;
use zuse_protocol::plugins::PluginDefinition;

/// The Plugins entry for servers that aren't in the catalog: the agent sets
/// one up in chat and its card offers Connect.
pub(crate) const ASK_AGENT_FOR_SERVER: &str = "Ask agent to add a server";

impl WorkspaceView {
    /// Start a chat whose composer asks the agent to add a server.
    pub(super) fn ask_agent_for_server(&mut self, cx: &mut Context<Self>) {
        if self.new_chat(cx) {
            self.input.update(cx, |input, cx| {
                input.set_value(crate::plugin_setup::ADD_SERVER_PROMPT.to_owned(), cx)
            });
        }
        cx.notify();
    }
    /// The plugin whose sign-in page is open, waiting for the user.
    fn attempt_plugin(&self) -> Option<String> {
        self.plugin_state
            .active_attempt()
            .then(|| self.plugin_state.attempt["pluginId"].as_str().map(str::to_owned))
            .flatten()
    }
    /// A row's "Waiting for sign-in…" with Reopen browser and Cancel.
    fn waiting_for_sign_in(&self, key: String, cx: &mut Context<Self>) -> Stateful<Div> {
        let busy = self.plugin_request.is_some();
        crate::plugin_detail::waiting_row(
            key.into(),
            self.plugin_state.attempt["authorizationUrl"].as_str(),
            busy,
            rgb(MUTED).into(),
            cx,
            |this: &mut Self, _, cx| {
                this.plugin_action(json!({"action":"cancel","tenantId":this.plugin_state.attempt_tenant(),"attemptId":this.plugin_state.attempt["id"]}));
                cx.notify();
            },
        )
    }
    pub(super) fn close_plugins_browse(&mut self) {
        self.plugin_setup = None;
        self.plugin_setup_events = None;
        self.plugins_browse = false;
        self.plugins_add_menu = false;
        self.plugin_detail = None;
        self.plugin_detail_menu = Default::default();
        if let Some(right_open) = self.plugins_return_right.take() {
            self.right_open = right_open;
        }
    }
    pub(super) fn open_plugins_browse(&mut self, cx: &mut Context<Self>) {
        self.close_usage(cx);
        if self.plugins_return_right.is_none() {
            self.plugins_return_right = Some(self.right_open);
        }
        self.right_open = false;
        self.settings = false;
        self.plugins_browse = true;
        self.plugins_add_menu = false;
        self.plugin_detail = None;
        self.plugin_detail_menu = Default::default();
        if self.cloud_account["user"].is_object() && self.plugin_request.is_none() {
            self.plugin_action(self.plugin_state.refresh());
        }
        cx.notify();
    }
    pub(super) fn connect_plugin(
        &mut self,
        definition: PluginDefinition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.connected || self.plugin_request.is_some() {
            return;
        }
        if !self.cloud_account["user"].is_object() {
            self.call(methods::CLOUD_ACCOUNT_SIGN_IN, json!({}));
            cx.notify();
            return;
        }
        if !self.plugin_state.can_add() {
            return;
        }
        let name = catalog::next_label(&self.plugin_state.snapshot, &definition);
        if definition.api_key_header.is_some() {
            self.plugin_detail_menu
                .connect_focus
                .get_or_insert_with(|| cx.focus_handle());
            // The key field opens in place: in the plugin's row, or on its page.
            self.open_plugin_setup(definition, None, window, cx);
            if let Some(form) = &self.plugin_setup {
                form.update(cx, |form, _| {
                    form.set_connection_label(name);
                    form.set_return_focus(self.plugin_detail_menu.connect_focus.clone());
                });
            }
        } else {
            self.plugin_action(json!({"action":"connect","tenantId":self.plugin_state.connect_tenant(),"pluginId":definition.id,"label":name,"requestId":uuid::Uuid::new_v4().to_string(),"returnTo":if self.browser_local {json!({"kind":"desktop","port":0})}else{json!({"kind":"web"})}}));
        }
        cx.notify();
    }
    fn plugin_detail_action(
        &mut self,
        action: crate::plugin_detail::Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::plugin_detail::Action;
        let definition = self.plugin_detail.as_ref().and_then(|id| {
            catalog::catalog(&self.plugin_state.snapshot, "", false)
                .into_iter()
                .find(|p| &p.id == id)
        });
        match action {
            Action::Back=>{self.plugin_setup=None;self.plugin_setup_events=None;self.plugin_detail=None;self.plugin_detail_menu=Default::default();},
            Action::MenuToggle=>self.plugin_detail_menu.toggle(),
            Action::MenuClose=>self.plugin_detail_menu.close(),
            Action::AccountMenu(id)=>self.plugin_detail_menu.toggle_account(id,window,cx),
            Action::AccountClose=>self.plugin_detail_menu.close_account(true,window,cx),
            Action::AccountDismiss => self.plugin_detail_menu.close_account(false,window,cx),
            Action::Connect=>if let Some(definition)=definition {self.connect_plugin(definition,window,cx);},
            Action::Toggle{id,enabled}=>self.plugin_action(json!({"action":"setEnabled","tenantId":self.plugin_state.row_tenant(&id),"connectionId":id,"enabled":enabled})),
            Action::Disconnect(id)=>self.plugin_action(json!({"action":"disconnect","tenantId":self.plugin_state.row_tenant(&id),"connectionId":id})),
            Action::Row(row_action,id)=>self.plugin_row_action(row_action,&id,window,cx),
            Action::RemoveServer=>if let Some(definition)=definition {
                self.ask_plugin_removal(zuse_protocol::plugin_state::Removal::Server,&definition.id,cx);
                if self.plugin_state.confirmation.is_some() {
                    let colors=crate::plugin_setup::SetupColors{text:rgb(TEXT).into(),muted:rgb(MUTED).into(),background:rgb(crate::shell::RAISED).into(),border:rgb(BORDER).into(),danger:rgb(0xf87171).into()};
                    let dialog=cx.new(|cx|crate::plugin_removal::ServerRemoval::new(definition.name,colors,window,cx));
                    self.plugin_detail_menu.removal_events=Some(cx.subscribe(&dialog,|this,_,event,cx| {
                        match event {crate::plugin_removal::Event::Cancel=>this.plugin_state.confirmation=None,crate::plugin_removal::Event::Remove=>this.confirm_plugin_removal(cx)}cx.notify();
                    }));
                    self.plugin_detail_menu.removal=Some(dialog);
                }
            },
        }
        cx.notify();
    }
    /// Sharing actions on a plugin row: share (dialog), make personal,
    /// connect your own account or reconnect, and removal.
    fn plugin_row_action(
        &mut self,
        action: crate::plugin_share::RowAction,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::plugin_share::{RowAction, ShareEvent};
        let Some(row) = self.plugin_state.row(id).cloned() else {
            return;
        };
        if !self.connected || self.plugin_request.is_some() {
            return;
        }
        let snapshot = self.plugin_state.snapshot.clone();
        match action {
            RowAction::Share => {
                let colors = crate::plugin_setup::SetupColors {
                    text: rgb(TEXT).into(),
                    muted: rgb(MUTED).into(),
                    background: rgb(crate::shell::RAISED).into(),
                    border: rgb(BORDER).into(),
                    danger: rgb(0xf87171).into(),
                };
                crate::plugin_share::open(
                    &mut self.plugin_detail_menu,
                    &row,
                    &snapshot,
                    colors,
                    window,
                    cx,
                    |this: &mut Self, event, cx| {
                        match event {
                            ShareEvent::Cancel => {
                                crate::plugin_share::close(&mut this.plugin_detail_menu)
                            }
                            ShareEvent::Submit(request) => {
                                if this.plugin_request.is_none() {
                                    this.plugin_detail_menu.share_sent = true;
                                    this.plugin_action(request.clone());
                                    if this.plugin_request.is_none() {
                                        crate::plugin_share::settle(
                                            &mut this.plugin_detail_menu,
                                            &mut this.plugin_state.notice,
                                            cx,
                                        );
                                    }
                                }
                            }
                        }
                        cx.notify();
                    },
                );
            }
            RowAction::Connect => {
                let definition = catalog::catalog(&snapshot, "", false)
                    .into_iter()
                    .find(|p| row["pluginId"] == p.id);
                match definition {
                    // The row expands in place with the key field.
                    Some(definition) if definition.api_key_header.is_some() => {
                        self.open_plugin_setup(definition, Some(id.to_owned()), window, cx);
                    }
                    _ => {
                        let return_to = if self.browser_local {
                            json!({"kind":"desktop","port":0})
                        } else {
                            json!({"kind":"web"})
                        };
                        self.plugin_action(crate::plugin_share::action_request(
                            action, &row, &snapshot, return_to,
                        ));
                    }
                }
            }
            _ => self.plugin_action(crate::plugin_share::action_request(
                action,
                &row,
                &snapshot,
                Value::Null,
            )),
        }
        cx.notify();
    }
    /// Whether anything shows above the list. `inline_attempt`: the list
    /// shows the pending sign-in in its plugin's row instead.
    fn plugin_has_status(&self, inline_attempt: bool) -> bool {
        (self.cloud_account["user"].is_object() && !self.plugin_state.can_add())
            || self.plugin_state.notice.is_some()
            || self.cloud_account["error"].is_string()
            || self.cloud_account["login"]["url"].is_string()
            || self.plugin_state.confirmation.is_some()
            || self.plugin_detail_menu.share.is_some()
            || (self.plugin_state.active_attempt() && !inline_attempt)
    }
    fn plugin_status(&self, inline_attempt: bool, cx: &mut Context<Self>) -> Div {
        let pending = self.plugin_state.active_attempt() && !inline_attempt;
        let only_overlay = (self.plugin_state.confirmation.is_some()
            || self.plugin_detail_menu.share.is_some())
            && self.plugin_state.notice.is_none()
            && !self.cloud_account["error"].is_string()
            && !self.cloud_account["login"]["url"].is_string()
            && !pending;
        let mut view = column().gap_3().when(only_overlay, |view| view.absolute());
        if let Some(notice) = &self.plugin_state.notice {
            view = view.child(
                div()
                    .id("plugin-notice")
                    .role(Role::Status)
                    .child(s::description_text(notice.clone())),
            );
        }
        if let Some(error) = self.cloud_account["error"].as_str() {
            view = view.child(s::description_text(error.to_owned()));
        }
        if let Some(url) = self.cloud_account["login"]["url"]
            .as_str()
            .filter(|url| url.starts_with("https://"))
            .map(str::to_owned)
        {
            view = view.child(
                row()
                    .gap_2()
                    .child(s::description_text("Finish signing in in your browser."))
                    .child(
                        s::button(
                            "authorize-account",
                            tr(cx, msg::native::continue_in_browser),
                        )
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                    ),
            );
        }
        if self.plugin_state.confirmation.is_some() {
            if let Some(dialog) = &self.plugin_detail_menu.removal {
                dialog.update(cx, |dialog, cx| {
                    dialog.sync(
                        self.plugin_request.is_some(),
                        self.plugin_state.notice.clone(),
                        cx,
                    )
                });
                view = view.child(div().absolute().child(dialog.clone()));
            }
        }
        if let Some(dialog) = &self.plugin_detail_menu.share {
            let busy = self.plugin_request.is_some();
            dialog.update(cx, |dialog, cx| dialog.sync(busy, cx));
            view = view.child(div().absolute().child(dialog.clone()));
        }
        if pending {
            let id = self.plugin_state.attempt["pluginId"]
                .as_str()
                .unwrap_or_default();
            let name = catalog::catalog(&self.plugin_state.snapshot, "", false)
                .into_iter()
                .find(|p| p.id == id)
                .map(|p| p.name)
                .unwrap_or_else(|| "plugin".into());
            view=view.child(crate::plugin_detail::pending(&name,self.plugin_state.attempt["authorizationUrl"].as_str(),self.plugin_request.is_some(),
                crate::plugin_setup::SetupColors{text:rgb(TEXT).into(),muted:rgb(MUTED).into(),background:s::card_bg(),border:rgb(BORDER).into(),danger:rgb(0xf87171).into()},cx,
                |this,_,cx| {this.plugin_action(json!({"action":"cancel","tenantId":this.plugin_state.attempt_tenant(),"attemptId":this.plugin_state.attempt["id"]}));cx.notify();}));
        }

        view
    }
    fn plugin_add(&self, cx: &mut Context<Self>) -> Div {
        column()
            .relative()
            .child(
                s::button("plugins-add", tr(cx, msg::chat::chat_composer_add_menu))
                    .child(icon("alt-arrow-down").size(px(12.)))
                    .aria_expanded(self.plugins_add_menu)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| {
                        let just_closed = this.plugins_add_closed.is_some_and(|time| {
                            time.elapsed() < std::time::Duration::from_millis(300)
                        });
                        this.plugins_add_menu = !this.plugins_add_menu && !just_closed;
                        this.plugins_add_closed = None;
                        cx.notify();
                    })),
            )
            .when(self.plugins_add_menu, |view| {
                view.child(
                    deferred(
                        s::card()
                            .absolute()
                            .top_full()
                            .right_0()
                            .mt(px(4.))
                            .w(px(224.))
                            .p_1()
                            .bg(rgb(crate::shell::RAISED))
                            .shadow_lg()
                            .occlude()
                            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                this.plugins_add_menu = false;
                                this.plugins_add_closed = Some(web_time::Instant::now());
                                cx.notify();
                            }))
                            .child(
                                control(
                                    "plugins-add-browse",
                                    tr(cx, msg::plugins::plugins_settings_browse),
                                )
                                .h(px(28.))
                                .justify_start()
                                .w_full()
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.open_plugins_browse(cx)),
                                ),
                            )
                            .when(self.cloud_account["user"].is_object(), |view| {
                                view.child(
                                    control("add-plugin-server", ASK_AGENT_FOR_SERVER)
                                        .h(px(28.))
                                        .justify_start()
                                        .w_full()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.plugins_add_menu = false;
                                            this.ask_agent_for_server(cx);
                                        })),
                                )
                            }),
                    )
                    .priority(2),
                )
            })
    }
    pub(super) fn cloud_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let query = self
            .plugin_installed_search
            .read(cx)
            .value(cx)
            .trim()
            .to_lowercase();
        let definitions = catalog::catalog(&self.plugin_state.snapshot, "", false);
        let all = self.plugin_state.snapshot["connections"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let connections: Vec<_> = all
            .iter()
            .filter(|connection| {
                let definition = definitions.iter().find(|p| connection["pluginId"] == p.id);
                format!(
                    "{} {}",
                    connection["label"].as_str().unwrap_or_default(),
                    definition
                        .map(|p| p.description.as_str())
                        .unwrap_or_default()
                )
                .to_lowercase()
                .contains(&query)
            })
            .cloned()
            .collect();
        let signed_in = self.cloud_account["user"].is_object();
        let busy = self.plugin_request.is_some();
        let attempt = self.attempt_plugin();
        let inline_attempt = attempt.as_ref().is_some_and(|plugin| {
            connections
                .iter()
                .any(|connection| connection["pluginId"] == plugin.as_str())
        });
        let mut view = column()
            .gap_4()
            .child(
                row()
                    .flex_wrap()
                    .justify_between()
                    .gap_2()
                    .child(
                        row()
                            .h(px(28.))
                            .p(px(2.))
                            .rounded(px(7.))
                            .bg(s::frame_bg().opacity(0.55))
                            .child(
                                control("plugins-settings-tab", format!("Plugins  {}", all.len()))
                                    .h(px(24.))
                                    .rounded(px(5.))
                                    .bg(rgb(BG)),
                            ),
                    )
                    .child(
                        row()
                            .gap(px(6.))
                            .child(
                                row()
                                    .w(px(192.))
                                    .min_w_0()
                                    .h(px(28.))
                                    .px(px(10.))
                                    .gap_2()
                                    .rounded(px(7.))
                                    .bg(s::frame_bg().opacity(0.55))
                                    .child(icon("magnifer").size(px(14.)).text_color(rgb(MUTED)))
                                    .child(self.plugin_installed_search.clone()),
                            )
                            .child(self.plugin_add(cx)),
                    ),
            )
            .when(self.plugin_has_status(inline_attempt), |view| {
                view.child(self.plugin_status(inline_attempt, cx))
            });
        if connections.is_empty() {
            view = view.child(
                column()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .py(px(48.))
                    .child(
                        s::description_text(if query.is_empty() {
                            "No plugins connected yet"
                        } else {
                            "No connected plugins match your search"
                        })
                        .text_size(px(12.)),
                    )
                    .when(query.is_empty(), |view| {
                        view.child(
                            row()
                                .gap_2()
                                .child(
                                    s::button(
                                        "plugins-browse",
                                        tr(cx, msg::plugins::plugins_settings_browse),
                                    )
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.open_plugins_browse(cx)),
                                    ),
                                )
                                .when(!signed_in, |view| {
                                    view.child(
                                        s::button("plugins-sign-in", tr(cx, msg::common::signIn))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.call(
                                                    methods::CLOUD_ACCOUNT_SIGN_IN,
                                                    json!({}),
                                                );
                                                cx.notify();
                                            })),
                                    )
                                }),
                        )
                    }),
            );
        } else {
            let mut card = s::card();
            for (index, connection) in connections.iter().enumerate() {
                let definition = definitions.iter().find(|p| connection["pluginId"] == p.id);
                let name = connection["label"]
                    .as_str()
                    .filter(|n| !n.is_empty())
                    .or_else(|| definition.map(|p| p.name.as_str()))
                    .unwrap_or("Plugin")
                    .to_owned();
                let description = definition
                    .map(|p| {
                        if p.custom {
                            p.url.as_deref().unwrap_or(&p.description)
                        } else {
                            &p.description
                        }
                    })
                    .unwrap_or_default()
                    .to_owned();
                let id = connection["id"].as_str().unwrap_or_default().to_owned();
                let enabled = connection["enabled"] != false;
                let workspace_row = connection["owner"] == "organization";
                let can_manage = !busy && self.plugin_state.can_manage_row(&id);
                let tenant = self.plugin_state.row_tenant(&id).map(str::to_owned);
                let badge = self
                    .plugin_state
                    .is_workspace()
                    .then(|| crate::plugin_share::owner_pill(connection));
                let status = crate::plugin_share::status_pill(connection);
                let detail = crate::plugin_share::row_detail(connection)
                    .map(str::to_owned)
                    .unwrap_or(description);
                let actions =
                    crate::plugin_share::row_actions(connection, &self.plugin_state.snapshot);
                let connect = actions.contains(&crate::plugin_share::RowAction::Connect);
                // Everything else lives in the row's ⋯ menu.
                let mut entries: Vec<(
                    &'static str,
                    &'static str,
                    &'static str,
                    bool,
                    Option<crate::plugin_share::RowAction>,
                )> = crate::plugin_share::menu_actions(connection, &self.plugin_state.snapshot)
                    .into_iter()
                    .map(|action| {
                        let glyph = match action {
                            crate::plugin_share::RowAction::Share => "tool-agent",
                            crate::plugin_share::RowAction::MakePersonal => "login",
                            _ => "link-broken",
                        };
                        (
                            action.key(),
                            glyph,
                            action.title(),
                            action.danger(),
                            Some(action),
                        )
                    })
                    .collect();
                if !workspace_row && can_manage {
                    entries.push(("disconnect", "link-broken", "Disconnect", true, None));
                }
                let menu_open = self.plugin_detail_menu.row_menu.as_deref() == Some(id.as_str());
                let menu = (!entries.is_empty()).then(|| {
                    let toggle = id.clone();
                    let mut trigger = div().relative().child(
                        icon_button(("plugin-row-menu", index), "more-horizontal", format!("{name} actions"))
                            .tab_index(0)
                            .when(busy, |view| view.opacity(0.5))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !busy {
                                    let menu = &mut this.plugin_detail_menu.row_menu;
                                    *menu = if menu.as_ref() == Some(&toggle) { None } else { Some(toggle.clone()) };
                                    cx.notify();
                                }
                            })),
                    );
                    if menu_open && !busy {
                        let mut list = crate::cloud_settings::kit::menu_surface()
                            .id(("plugin-row-menu-list", index))
                            .role(Role::Menu)
                            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                this.plugin_detail_menu.row_menu = None;
                                cx.notify();
                            }));
                        for (key, glyph, title, danger, action) in entries {
                            let row_id = id.clone();
                            let tenant = tenant.clone();
                            list = list.child(
                                crate::cloud_settings::kit::menu_item((SharedString::from(format!("plugin-row-{key}")), index), glyph, title, danger)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.plugin_detail_menu.row_menu = None;
                                        match action {
                                            Some(action) => this.plugin_row_action(action, &row_id, window, cx),
                                            None => this.plugin_action(json!({"action":"disconnect","tenantId":tenant,"connectionId":row_id})),
                                        }
                                        cx.notify();
                                    })),
                            );
                        }
                        trigger = trigger.child(
                            div().absolute().right(px(0.)).top(relative(1.)).child(deferred(
                                anchored()
                                    .anchor(Anchor::TopRight)
                                    .offset(point(px(0.), px(4.)))
                                    .snap_to_window_with_margin(px(8.))
                                    .child(list),
                            )),
                        );
                    }
                    trigger
                });
                let connect_id = id.clone();
                let waiting = attempt
                    .as_ref()
                    .is_some_and(|plugin| connection["pluginId"] == plugin.as_str());
                let form = self.plugin_setup.clone().filter(|form| {
                    form.read(cx).workspace_plugin_id.as_deref() == Some(id.as_str())
                });
                let connect = connect && !waiting && form.is_none();
                let detail = if waiting {
                    crate::plugin_detail::WAITING_DETAIL.to_owned()
                } else {
                    detail
                };
                card=card.child(s::setting_row(index==0).items_center().flex_nowrap().gap_3()
                    .child(catalog::logo(definition.map(|p|p.domain.as_str()).unwrap_or_default(),&name,32.,s::frame_bg(),rgb(MUTED).into()))
                    .child(column().flex_1().min_w_0().gap(px(2.))
                        .child(row().gap_2().min_w_0().child(s::title_text(name).text_size(px(13.)).truncate())
                            .children(badge)
                            .children(status))
                        .child(s::description_text(detail).text_size(px(12.)).truncate()))
                    .when(connect, |view| {
                        view.child(crate::cloud_settings::kit::primary_button(("plugin-row-connect", index), "Connect", !busy)
                            .on_click(cx.listener(move |this, _, window, cx| if !busy {
                                this.plugin_row_action(crate::plugin_share::RowAction::Connect, &connect_id, window, cx)
                            })))
                    })
                    .when(waiting, |view| view.child(self.waiting_for_sign_in(format!("plugin-row-waiting-{index}"), cx)))
                    // Keep toggles aligned on rows without a menu.
                    .child(match menu { Some(menu) => menu.into_any_element(), None => div().size(px(28.)).flex_none().into_any_element() })
                    .child(s::toggle(("toggle-plugin",index),enabled,tr(cx, msg::native::enable_plugin)).tab_index(0)
                        .when(!can_manage,|view|view.opacity(0.5)).on_click(cx.listener(move|this,_,_,cx|if can_manage{this.plugin_action(json!({"action":"setEnabled","tenantId":tenant,"connectionId":id,"enabled":!enabled}));cx.notify();}))));
                if let Some(form) = form {
                    card = card.child(div().pl(px(60.)).pr(px(16.)).pb(px(4.)).child(form));
                }
            }
            view = view.child(
                s::frame()
                    .child(s::header(tr(cx, msg::plugins::plugins_connected), ""))
                    .child(card),
            );
        }
        view.into_any_element()
    }
    fn catalog_rows(
        &self,
        title: &'static str,
        key: &'static str,
        items: Vec<PluginDefinition>,
        has_form: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = items
            .into_iter()
            .enumerate()
            .map(|(index, definition)| {
                let id = definition.id.clone();
                let connect = definition.clone();
                let connected = catalog::connected(&self.plugin_state.snapshot, &id);
                let waiting = !connected && self.attempt_plugin().as_deref() == Some(id.as_str());
                let mut shown = definition.clone();
                if waiting {
                    shown.description = crate::plugin_detail::WAITING_DETAIL.into();
                }
                let form = self
                    .plugin_setup_for(&id, cx)
                    .filter(|_| has_form);
                let row = row()
                    .id((key, index))
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .p_2()
                    .rounded(px(10.))
                    .hover(|view| view.bg(s::frame_bg().opacity(0.45)))
                    .child(
                        row()
                            .id((SharedString::from(format!("{key}-open")), index))
                            .role(Role::Button)
                            .aria_label(format!("Open {} details", definition.name))
                            .tab_index(0)
                            .cursor_pointer()
                            .flex_1()
                            .min_w_0()
                            .gap_3()
                            .child(catalog::logo(
                                &definition.domain,
                                &definition.name,
                                36.,
                                s::frame_bg(),
                                rgb(MUTED).into(),
                            ))
                            .child(catalog::title(
                                &shown,
                                rgb(TEXT).into(),
                                rgb(MUTED).into(),
                                s::frame_bg(),
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.plugin_detail = Some(id.clone());
                                this.plugin_detail_menu = Default::default();
                                cx.notify();
                            })),
                    )
                    .when(waiting, |view| {
                        view.child(self.waiting_for_sign_in(format!("{key}-waiting-{index}"), cx))
                    })
                    .when(!waiting && form.is_none(), |view| view.child(
                        icon_button(
                            (SharedString::from(format!("{key}-connect")), index),
                            if connected { "check" } else { "plus" },
                            if connected {
                                crate::localization::text("plugins-plugins_connected", cx)
                            } else {
                                ("Connect plugin").to_string()
                            },
                        )
                        .when(
                            !connected
                                && (self.plugin_request.is_some()
                                    || self.plugin_state.active_attempt()
                                    || !self.plugin_state.can_add()),
                            |v| v.opacity(0.5).cursor_default(),
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                if connected {
                                    this.plugin_detail = Some(connect.id.clone());
                                    this.plugin_detail_menu = Default::default();
                                    cx.notify();
                                } else {
                                    this.connect_plugin(connect.clone(), window, cx);
                                }
                            },
                        )),
                    ));
                // A key plugin's row expands in place with its key field.
                column()
                    .child(row)
                    .when_some(form, |view, form| {
                        view.child(div().pl(px(16.)).pr(px(8.)).child(form))
                    })
            })
            .collect::<Vec<_>>();
        let mut entries = rows.into_iter();
        let mut grid = column().gap(px(2.));
        while let Some(left) = entries.next() {
            if self.viewport_width < 1024. {
                grid = grid.child(left);
            } else {
                grid = grid.child(
                    row()
                        .gap(px(16.))
                        .child(div().flex_1().min_w_0().child(left))
                        .child(div().flex_1().min_w_0().children(entries.next())),
                );
            }
        }
        column()
            .gap(px(4.))
            .child(
                div()
                    .px(px(8.))
                    .pb(px(4.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(title),
            )
            .child(grid)
            .into_any_element()
    }
    pub(super) fn plugins_page_view(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let listing = catalog::browse(
            &self.plugin_state.snapshot,
            &self.plugin_search.read(cx).value(cx),
            self.plugin_connected_only,
            self.plugin_catalog_page,
        );
        let connected_count = catalog::connected_count(&self.plugin_state.snapshot);
        let query = self.plugin_search.read(cx).value(cx);
        let detail = self.plugin_detail.as_ref().and_then(|id| {
            catalog::catalog(&self.plugin_state.snapshot, "", false)
                .into_iter()
                .find(|p| &p.id == id)
        });
        let mut content = column()
            .flex_none()
            .text_size(px(12.))
            .line_height(px(16.))
            .w_full()
            .max_w(px(768.))
            .mx_auto()
            .px(px(if self.content_width < 800. { 16. } else { 32. }))
            .py(px(32.))
            .gap_5();
        // The list shows a pending sign-in in its plugin's row.
        let inline_attempt = detail.is_none()
            && self.attempt_plugin().is_some_and(|plugin| {
                listing
                    .sections
                    .iter()
                    .any(|section| section.items.iter().any(|item| item.id == plugin))
            });
        let status = self
            .plugin_has_status(inline_attempt)
            .then(|| self.plugin_status(inline_attempt, cx));
        if let Some(definition) = detail {
            let form = self.plugin_setup_for(&definition.id, cx);
            content = content.children(status).child(crate::plugin_detail::render(
                &definition,
                &self.plugin_state.snapshot,
                self.plugin_request.is_some() || self.plugin_state.active_attempt(),
                &mut self.plugin_detail_menu,
                form,
                crate::plugin_setup::SetupColors {
                    text: rgb(TEXT).into(),
                    muted: rgb(MUTED).into(),
                    background: s::card_bg(),
                    border: rgb(BORDER).into(),
                    danger: rgb(0xf87171).into(),
                },
                cx,
                Self::plugin_detail_action,
            ));
        } else {
            content = content
                .child(
                    column()
                        .items_start()
                        .gap_4()
                        .child(
                            column()
                                .min_w_0()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(20.))
                                        .line_height(px(28.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(tr(cx, msg::plugins::plugins_back)),
                                )
                                .child(
                                    s::description_text(tr(cx, msg::plugins::plugins_subtitle))
                                        .text_size(px(12.)),
                                ),
                        )
                        .child(
                            row()
                                .gap(px(6.))
                                .child(
                                    row()
                                        .w(px(224.))
                                        .h(px(28.))
                                        .px(px(10.))
                                        .gap_2()
                                        .rounded(px(7.))
                                        .bg(s::frame_bg().opacity(0.55))
                                        .child(
                                            icon("magnifer").size(px(14.)).text_color(rgb(MUTED)),
                                        )
                                        .child(self.plugin_search.clone()),
                                )
                                .when(self.cloud_account["user"].is_object(), |view| {
                                    view.child(
                                        s::button("browse-add-server", ASK_AGENT_FOR_SERVER)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.ask_agent_for_server(cx)
                                            })),
                                    )
                                })
                                .child(
                                    icon_button(
                                        "refresh-plugins",
                                        "refresh",
                                        crate::localization::text("plugins-plugins_refresh", cx),
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.plugin_action(this.plugin_state.refresh());
                                            cx.notify();
                                        },
                                    )),
                                ),
                        ),
                )
                .child(
                    row()
                        .h(px(28.))
                        .p(px(2.))
                        .rounded(px(7.))
                        .bg(s::frame_bg().opacity(0.55))
                        .self_start()
                        .children([(false, "Browse"), (true, "Connected")].map(
                            |(connected, title)| {
                                control(
                                    if connected {
                                        "plugin-tab-connected"
                                    } else {
                                        "plugin-tab-browse"
                                    },
                                    title,
                                )
                                .h(px(24.))
                                .rounded(px(5.))
                                .when(connected && connected_count > 0, |view| {
                                    view.gap(px(6.)).child(
                                        div()
                                            .text_color(rgb(MUTED))
                                            .child(connected_count.to_string()),
                                    )
                                })
                                .when(self.plugin_connected_only == connected, |view| {
                                    view.bg(rgb(BG))
                                })
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.plugin_connected_only = connected;
                                        this.plugin_catalog_page = 0;
                                        cx.notify();
                                    },
                                ))
                            },
                        )),
                );
            content = content.children(status);
            if !self.cloud_account["user"].is_object() {
                let busy = self.cloud_account.is_null()
                    || self.cloud_account["login"].is_object()
                    || self
                        .pending
                        .values()
                        .any(|method| method == methods::CLOUD_ACCOUNT_SIGN_IN);
                content = content.child(catalog::signed_out(
                    busy,
                    |this, _, cx| {
                        if this.cloud_account["user"].is_object()
                            || this.cloud_account["login"].is_object()
                            || this
                                .pending
                                .values()
                                .any(|method| method == methods::CLOUD_ACCOUNT_SIGN_IN)
                        {
                            return;
                        }
                        this.call(methods::CLOUD_ACCOUNT_SIGN_IN, json!({}));
                        cx.notify();
                    },
                    cx,
                ));
            } else if !self.plugin_state.snapshot["catalog"].is_array() {
                content = content.child(div().py(px(32.)).text_color(rgb(MUTED)).child(
                    if self.plugin_request.is_some() {
                        crate::localization::text("plugins-plugins_loading", cx)
                    } else {
                        self.plugin_state.unavailable_message()
                    },
                ));
            } else if listing.sections.is_empty() {
                content = content.child(
                    div()
                        .py(px(48.))
                        .text_center()
                        .text_color(rgb(MUTED))
                        .child(if query.trim().is_empty() {
                            "No plugins connected yet"
                        } else {
                            "No plugins match your search"
                        }),
                );
            } else {
                // A plugin listed twice (Featured and All) opens its key field once.
                let mut form_shown = false;
                for section in listing.sections {
                    let has_form = !form_shown
                        && self.plugin_setup.as_ref().is_some_and(|form| {
                            let id = form.read(cx).plugin_id();
                            section.items.iter().any(|item| item.id == id)
                        });
                    form_shown |= has_form;
                    content = content.child(self.catalog_rows(
                        section.title,
                        section.key,
                        section.items,
                        has_form,
                        cx,
                    ));
                }
                if listing.more {
                    content = content.child(
                        s::button("plugins-show-more", tr(cx, msg::plugins::plugins_show_more))
                            .self_start()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.plugin_catalog_page += 1;
                                cx.notify();
                            })),
                    );
                }
            }
        }
        column()
            .size_full()
            .min_h_0()
            .child(
                column()
                    .id("plugins-page")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(content),
            )
            .into_any_element()
    }
}
