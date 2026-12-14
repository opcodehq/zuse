//! The inline key form for catalog plugins that sign in with an API key:
//! the plugin's row (or its page) expands in place with the key field,
//! Cancel and Connect. Shared by both GPUI frontends.
use crate::localization::message as tr;
use gpui::{prelude::*, *};
use gpui_base::input::{InputEditorStyle, InputEvent, InputState};
use zuse_i18n::messages as msg;
use zuse_protocol::{
    plugin_setup::api_key,
    plugins::{PluginDefinition, PluginRequest, PluginReturnTo},
};

/// What "Ask agent to add a server" starts a chat with: the user finishes
/// the sentence with a URL or command, the agent sets the server up and its
/// card in the chat offers Connect.
pub const ADD_SERVER_PROMPT: &str = "Add this MCP server so I can connect it: ";

pub enum SetupEvent {
    Submit(PluginRequest),
    Cancel,
}

#[derive(Clone, Copy, PartialEq)]
pub struct SetupColors {
    pub text: Hsla,
    pub muted: Hsla,
    pub background: Hsla,
    pub border: Hsla,
    pub danger: Hsla,
}

pub struct PluginSetup {
    tenant: String,
    plugin: PluginDefinition,
    return_to: PluginReturnTo,
    /// The new connection's name.
    label: String,
    dialog_focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    focus_on_mount: bool,
    focus_at_open: Option<FocusHandle>,
    cancel_focus: FocusHandle,
    submit_focus: FocusHandle,
    secret: Entity<InputState>,
    error: Option<&'static str>,
    menu: Option<crate::input::edit_menu::EditMenu>,
    pub busy: bool,
    pub colors: SetupColors,
    /// The workspace plugin a catalog connection reconnects or signs in for.
    pub workspace_plugin_id: Option<String>,
    _inputs: Vec<Subscription>,
}
impl EventEmitter<SetupEvent> for PluginSetup {}
impl crate::input::edit_menu::Host for PluginSetup {
    fn edit_menu(&mut self) -> &mut Option<crate::input::edit_menu::EditMenu> {
        &mut self.menu
    }
}
impl PluginSetup {
    pub fn new(
        tenant: String,
        plugin: PluginDefinition,
        return_to: PluginReturnTo,
        colors: SetupColors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let style = InputEditorStyle {
            foreground: colors.text.into(),
            muted_foreground: colors.muted.into(),
            background: colors.background.into(),
            border: colors.border.into(),
            caret: colors.text.into(),
            ..Default::default()
        };
        let owner = cx.weak_entity();
        let secret = cx.new(|cx| {
            let mut input = InputState::new(window, cx)
                .placeholder("API key")
                .masked(true);
            input.set_editor_style(style);
            input.on_context_menu(crate::input::edit_menu::handler(
                owner.clone(),
                input.focus_handle(cx),
            ));
            input
        });
        let subscription = cx.subscribe(&secret, |this, input, event: &InputEvent, cx| {
            match event {
                InputEvent::PressEnter { shift: false, .. } => {
                    this.submit(cx);
                    return;
                }
                InputEvent::ClipboardReadFailed => {
                    this.error = Some(crate::input::CLIPBOARD_PASTE_ERROR);
                }
                InputEvent::ClipboardWriteFailed => {
                    this.error = Some(crate::input::CLIPBOARD_COPY_ERROR);
                }
                InputEvent::Change => this.error = None,
                InputEvent::ClipboardWriteSucceeded
                    if matches!(
                        this.error,
                        Some(crate::input::CLIPBOARD_PASTE_ERROR | crate::input::CLIPBOARD_COPY_ERROR)
                    ) =>
                {
                    this.error = None;
                }
                _ => {}
            }
            // Focus changes must repaint the editor's platform text handler.
            input.update(cx, |_, cx| cx.notify());
            cx.notify();
        });
        let return_focus = window.focused(cx);
        Self {
            tenant,
            label: plugin.name.clone(),
            plugin,
            return_to,
            dialog_focus: cx.focus_handle(),
            focus_at_open: return_focus.clone(),
            return_focus,
            focus_on_mount: true,
            cancel_focus: cx.focus_handle().tab_stop(true),
            submit_focus: cx.focus_handle().tab_stop(true),
            secret,
            error: None,
            menu: None,
            busy: false,
            workspace_plugin_id: None,
            colors,
            _inputs: vec![subscription],
        }
    }
    /// The catalog plugin this form connects.
    pub fn plugin_id(&self) -> &str {
        &self.plugin.id
    }
    pub fn set_connection_label(&mut self, label: String) {
        self.label = label;
    }
    /// Puts the form in a review state: `error` or `busy`. For fixtures.
    #[doc(hidden)]
    pub fn fixture_state(&mut self, state: &str, cx: &mut Context<Self>) {
        match state {
            "error" => {
                self.error = Some("Enter an API key without line breaks or control characters.")
            }
            "busy" => self.busy = true,
            _ => {}
        }
        cx.notify();
    }
    pub fn set_return_focus(&mut self, focus: Option<FocusHandle>) {
        if focus.is_some() {
            self.return_focus = focus;
        }
    }
    pub fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let Some(focus) = self.return_focus.clone() {
            window.on_next_frame(move |window, cx| window.focus(&focus, cx));
        }
        cx.emit(SetupEvent::Cancel);
    }
    fn inline(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let focus = self.secret.read(cx).focus_handle(cx);
        let enabled = !self.busy && !self.secret.read(cx).value().trim().is_empty();
        div()
            .id("plugin-inline-key")
            .flex()
            .flex_col()
            .track_focus(&self.dialog_focus)
            .tab_group()
            .tab_stop(false)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => this.cancel(window, cx),
                    "tab" => {
                        if event.keystroke.modifiers.shift {
                            window.focus_prev(cx);
                        } else {
                            window.focus_next(cx);
                        }
                        if !this.dialog_focus.contains_focused(window, cx) {
                            let focus = if event.keystroke.modifiers.shift {
                                this.submit_focus.clone()
                            } else {
                                this.secret.read(cx).focus_handle(cx)
                            };
                            window.focus(&focus, cx);
                        }
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .py(px(8.))
                    .child(crate::plugin_detail::add_glyph(self.colors))
                    .child(
                        div()
                            .id("API key")
                            .debug_selector(|| "API key".into())
                            .flex_1()
                            .min_w_0()
                            .h(px(28.))
                            .relative()
                            .when(focus.is_focused(window), |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .inset(px(-2.))
                                        .rounded(px(8.))
                                        .border_2()
                                        .border_color(crate::palette::rgb(0x89ca21).opacity(0.24)),
                                )
                            })
                            .text_size(px(13.))
                            .when(!self.secret.read(cx).value().is_empty(), |d| {
                                d.font_family("Geist Mono")
                            })
                            .rounded(px(6.))
                            .bg(crate::palette::rgb(crate::shell::BG).opacity(0.7))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .cursor_text()
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                window.focus(&focus, cx)
                            })
                            .child(self.secret.clone()),
                    )
                    .child(
                        div()
                            .id("cancel-plugin-setup")
                            .role(Role::Button)
                            .aria_label(tr(cx, msg::common::cancel))
                            .track_focus(&self.cancel_focus)
                            .tab_index(0)
                            .h(px(28.))
                            .px(px(15.))
                            .border_1()
                            .border_color(transparent_black())
                            .rounded(px(7.))
                            .flex()
                            .items_center()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .cursor_pointer()
                            .child(tr(cx, msg::common::cancel))
                            .hover(|d| d.bg(self.colors.border.opacity(0.4)))
                            .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx)))
                            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    this.cancel(window, cx);
                                    cx.stop_propagation();
                                }
                            })),
                    )
                    .child(
                        crate::styling::solid_action(
                            "submit-plugin-setup",
                            "Connect",
                            enabled,
                            true,
                        )
                        .px(px(15.))
                        .text_size(px(12.))
                        .track_focus(&self.submit_focus)
                        .tab_index(0)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if enabled {
                                this.submit(cx)
                            }
                        }))
                        .on_key_down(cx.listener(
                            move |this, event: &KeyDownEvent, _, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    if enabled {
                                        this.submit(cx)
                                    }
                                    cx.stop_propagation();
                                }
                            },
                        )),
                    ),
            )
            .when_some(self.error, |d, error| {
                d.child(
                    div()
                        .id("plugin-form-error")
                        .role(Role::Alert)
                        .text_color(self.colors.danger)
                        .pb(px(8.))
                        .child(error),
                )
            })
            .when_some(self.menu.as_ref(), |d, menu| {
                d.child(crate::input::edit_menu::render(menu, cx))
            })
            .into_any_element()
    }
    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let label = self.label.trim();
        let secret = self.secret.read(cx).value().to_string();
        let result = if label.is_empty() || label.chars().count() > 60 {
            Err("Enter a connection name between 1 and 60 characters.")
        } else {
            self.plugin
                .api_key_header
                .as_ref()
                .map(|header| api_key(header, &secret).map(|key| key.value))
                .transpose()
                .map(|api_key| PluginRequest::Connect {
                    tenant_id: self.tenant.clone(),
                    plugin_id: self.plugin.id.clone(),
                    label: label.into(),
                    request_id: uuid::Uuid::new_v4().to_string(),
                    return_to: Some(self.return_to.clone()),
                    api_key,
                    workspace_plugin_id: self.workspace_plugin_id.clone(),
                })
        };
        match result {
            Ok(request) => {
                self.error = None;
                cx.emit(SetupEvent::Submit(request));
            }
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }
}
impl Render for PluginSetup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.focus_on_mount {
            self.focus_on_mount = false;
            let current = window.focused(cx);
            if !self.busy && (current.is_none() || current == self.focus_at_open) {
                window.focus(&self.secret.read(cx).focus_handle(cx), cx);
                self.secret.update(cx, |_, cx| cx.notify());
            }
        }
        self.inline(window, cx)
    }
}

impl crate::WorkspaceView {
    /// Expand `plugin`'s key form in place. `workspace_plugin`: sign in for
    /// that workspace plugin (in the snapshot's workspace) instead of adding
    /// a new connection.
    pub(super) fn open_plugin_setup(
        &mut self,
        plugin: PluginDefinition,
        workspace_plugin: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.plugin_state.active_attempt() {
            self.plugin_state.notice =
                Some("Finish or cancel the current plugin sign-in first.".into());
            cx.notify();
            return;
        }
        if !self.connected
            || self.plugin_request.is_some()
            || self.cloud_account["user"]["id"].as_str().is_none()
            || (workspace_plugin.is_none() && !self.plugin_state.can_add())
        {
            return;
        }
        // New connections from a workspace view go to Personal.
        let Some(tenant) = (match workspace_plugin {
            Some(_) => self.plugin_state.tenant(),
            None => self.plugin_state.connect_tenant(),
        })
        .map(str::to_owned) else {
            return;
        };
        let owner = self.cloud_account["user"]["id"].clone();
        let expected = tenant.clone();
        let signs_in = workspace_plugin.is_some();
        let colors = SetupColors {
            text: crate::palette::rgb(crate::shell::TEXT).into(),
            muted: crate::palette::rgb(crate::shell::MUTED).into(),
            background: crate::palette::rgb(crate::shell::RAISED).into(),
            border: crate::settings_style::card_border(),
            danger: crate::palette::rgb(0xf87171).into(),
        };
        let return_to = if self.browser_local {
            PluginReturnTo::Desktop { port: 0 }
        } else {
            PluginReturnTo::Web
        };
        let form = cx.new(|cx| {
            let mut form = PluginSetup::new(tenant, plugin, return_to, colors, window, cx);
            form.workspace_plugin_id = workspace_plugin;
            form
        });
        self.plugin_setup_events = Some(cx.subscribe(&form, move |this, _, event, cx| {
            match event {
                SetupEvent::Cancel => {
                    this.plugin_setup = None;
                    this.plugin_setup_events = None;
                }
                SetupEvent::Submit(request) => {
                    if !this.connected
                        || this.plugin_request.is_some()
                        || this.cloud_account["user"]["id"] != owner
                        || (this.plugin_state.connect_tenant() != Some(expected.as_str())
                            && this.plugin_state.tenant() != Some(expected.as_str()))
                        || (!signs_in && !this.plugin_state.can_add())
                    {
                        return;
                    }
                    this.plugin_setup = None;
                    this.plugin_setup_events = None;
                    if let Ok(value) = serde_json::to_value(request) {
                        this.plugin_action(value);
                    }
                }
            }
            cx.notify();
        }));
        self.plugin_setup = Some(form);
        cx.notify();
    }
    /// The key form open for `plugin_id`'s row, when there is one.
    pub(super) fn plugin_setup_for(&self, plugin_id: &str, cx: &App) -> Option<Entity<PluginSetup>> {
        self.plugin_setup
            .clone()
            .filter(|form| form.read(cx).plugin_id() == plugin_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::channel::mpsc;
    use std::prelude::v1::test;
    fn keyed() -> PluginDefinition {
        PluginDefinition {
            id: "keyed".into(),
            name: "Keyed".into(),
            description: String::new(),
            domain: String::new(),
            category: None,
            featured: false,
            custom: false,
            url: None,
            api_key_header: Some("Authorization".into()),
            command: None,
        }
    }
    fn fixture(
        cx: &mut TestAppContext,
    ) -> (
        WindowHandle<crate::WorkspaceView>,
        mpsc::UnboundedReceiver<serde_json::Value>,
        mpsc::UnboundedSender<serde_json::Value>,
    ) {
        cx.update(crate::initialize);
        let (requests, rx) = mpsc::unbounded();
        let (events, frames) = mpsc::unbounded();
        let window = cx.add_window(|window, cx| {
            crate::WorkspaceView::new(
                crate::Transport {
                    requests,
                    events: frames,
                },
                window,
                cx,
            )
        });
        window
            .update(cx, |view, window, cx| {
                view.connected = true;
                view.connection_epoch = 1;
                view.cloud_account = serde_json::json!({"user":{"id":"owner"}});
                view.plugin_state.snapshot =
                    serde_json::json!({"kind":"snapshot","tenantId":"tenant","canManage":true});
                view.open_plugin_setup(keyed(), None, window, cx);
            })
            .unwrap();
        (window, rx, events)
    }
    fn fill(
        view: &mut crate::WorkspaceView,
        window: &mut Window,
        cx: &mut Context<crate::WorkspaceView>,
    ) -> Entity<PluginSetup> {
        let form = view.plugin_setup.clone().unwrap();
        form.update(cx, |form, cx| {
            form.secret
                .update(cx, |input, cx| input.set_value("fixture-key", window, cx));
        });
        form
    }
    #[gpui::test]
    fn setup_submits_once_and_discards_the_credential_form(cx: &mut TestAppContext) {
        let (window, mut requests, _events) = fixture(cx);
        window
            .update(cx, |view, window, cx| {
                assert!(view.plugin_setup_for("keyed", cx).is_some());
                assert!(view.plugin_setup_for("other", cx).is_none());
                let form = fill(view, window, cx);
                form.update(cx, |form, cx| form.submit(cx));
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |view, _, _| {
                assert!(view.plugin_setup.is_none());
                assert!(view.plugin_setup_events.is_none());
                assert!(view.plugin_request.is_some());
            })
            .unwrap();
        let mut writes = vec![];
        while let Ok(request) = requests.try_recv() {
            if request["method"] == zuse_protocol::methods::PLUGINS {
                writes.push(request);
            }
        }
        assert_eq!(writes.len(), 1);
        let params = &writes[0]["params"];
        assert_eq!(params["tenantId"], "tenant");
        assert_eq!(params["apiKey"], "Bearer fixture-key");
        assert_eq!(params["returnTo"]["kind"], "web");
    }
    #[gpui::test]
    fn setup_rejects_stale_account_tenant_and_management_authority(cx: &mut TestAppContext) {
        for condition in 0..4 {
            let (window, mut requests, _events) = fixture(cx);
            window
                .update(cx, |view, window, cx| {
                    let form = fill(view, window, cx);
                    match condition {
                        0 => view.cloud_account = serde_json::json!({"user":{"id":"another"}}),
                        1 => view.plugin_state.snapshot["tenantId"] = serde_json::json!("another"),
                        2 => view.plugin_state.snapshot["canManage"] = serde_json::json!(false),
                        _ => view.connected = false,
                    }
                    form.update(cx, |form, cx| form.submit(cx));
                })
                .unwrap();
            cx.run_until_parked();
            while let Ok(request) = requests.try_recv() {
                assert_ne!(request["method"], zuse_protocol::methods::PLUGINS);
            }
        }
    }
}
