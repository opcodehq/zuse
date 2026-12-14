//! Shared workspace plugin presentation for both GPUI frontends: owner
//! badges, the per-row sharing actions and the "Share with workspace" dialog.
//! The host sends the requests and reconciles them through `PluginState`.
use crate::plugin_setup::SetupColors;
use gpui::{prelude::*, *};
use gpui_base::input::{InputEditorStyle, InputEvent, InputState};
use serde_json::{Value, json};
use zuse_protocol::plugins::{
    PluginNameError, PluginSignIn, is_local_server, validate_workspace_plugin_name,
};

/// Who a plugin row belongs to, as shown on its badge: "Only you" for the
/// member's own, "Shared" for the workspace's.
pub fn owner_badge(row: &Value) -> String {
    if row["owner"] != "organization" {
        return "Only you".into();
    }
    match row["sharedBy"]["name"]
        .as_str()
        .filter(|name| !name.is_empty())
    {
        Some(name) => format!("Shared by {name}"),
        None => "Shared".into(),
    }
}

/// The owner as a status pill: the member's own is neutral, a shared
/// plugin carries the accent.
pub fn owner_pill(row: &Value) -> Div {
    use crate::cloud_settings::kit::{Tone, pill};
    pill(
        owner_badge(row),
        if row["owner"] == "organization" {
            Tone::Progress
        } else {
            Tone::Neutral
        },
    )
}

/// A workspace plugin the caller still has to sign in to.
pub fn needs_connection(row: &Value) -> bool {
    row["owner"] == "organization"
        && (row["state"] == "needs-auth"
            || (row["signIn"] == "member" && !row["memberConnectionId"].is_string()))
}

/// "Needs connection" as a warning pill, for rows that need it.
pub fn status_pill(row: &Value) -> Option<Div> {
    use crate::cloud_settings::kit::{Tone, pill};
    needs_connection(row).then(|| pill("Needs connection", Tone::Attention))
}

/// The line under a row's name when the pills don't say it all.
pub fn row_detail(row: &Value) -> Option<&'static str> {
    if row["shadowed"] == true {
        // Only a plugin on this computer takes a shared plugin's place.
        Some("A plugin on this computer with this name is used instead")
    } else if row["state"] == "needs-auth" {
        Some("Reconnect to grant access")
    } else if not_used_here(row) {
        Some("Not used in this workspace's chats until you share it")
    } else if needs_connection(row) && row["signIn"] == "member" {
        Some("Each member connects their own account")
    } else {
        None
    }
}

/// A hosted plugin from the member's personal space listed in a workspace
/// snapshot so it can be shared. The workspace's chats never use it; a
/// plugin on this computer still runs in this computer's chats.
fn not_used_here(row: &Value) -> bool {
    row["owner"] != "organization"
        && row["tenantId"]
            .as_str()
            .is_some_and(|tenant| tenant.starts_with("personal:"))
        && !row["id"].as_str().is_some_and(is_local_server)
}

/// The row actions that belong in its ⋯ menu: everything but Connect,
/// which is the row's one visible button when needed.
pub fn menu_actions(row: &Value, snapshot: &Value) -> Vec<RowAction> {
    row_actions(row, snapshot)
        .into_iter()
        .filter(|action| *action != RowAction::Connect)
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowAction {
    /// Move a personal plugin into the workspace.
    Share,
    /// Move a workspace plugin back to its sharer.
    MakePersonal,
    /// Sign in for a workspace plugin: your own account, or a reconnect.
    Connect,
    /// Disconnect your own account from an "each member" plugin.
    DisconnectMine,
    /// Remove a workspace plugin for everyone (admins).
    Remove,
}
impl RowAction {
    pub fn title(self) -> &'static str {
        match self {
            Self::Share => "Share with workspace",
            Self::MakePersonal => "Make personal",
            Self::Connect => "Connect",
            Self::DisconnectMine => "Disconnect my account",
            Self::Remove => "Remove from workspace",
        }
    }
    pub fn danger(self) -> bool {
        matches!(self, Self::DisconnectMine | Self::Remove)
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Share => "share",
            Self::MakePersonal => "make-personal",
            Self::Connect => "connect",
            Self::DisconnectMine => "disconnect-mine",
            Self::Remove => "remove",
        }
    }
}

/// The sharing actions the caller may take on a row of `snapshot`.
pub fn row_actions(row: &Value, snapshot: &Value) -> Vec<RowAction> {
    let workspace_snapshot = snapshot["tenantId"]
        .as_str()
        .is_some_and(|tenant| tenant.starts_with("organization:"));
    let id = row["id"].as_str().unwrap_or_default();
    let mut actions = Vec::new();
    if row["owner"] != "organization" {
        if workspace_snapshot && row["canShare"] == true && !is_local_server(id) {
            actions.push(RowAction::Share);
        }
        return actions;
    }
    let member = row["signIn"] == "member";
    let mine = row["memberConnectionId"].is_string();
    if row["state"] == "needs-auth" || (member && !mine) {
        actions.push(RowAction::Connect);
    }
    if row["canUnshare"] == true {
        actions.push(RowAction::MakePersonal);
    }
    if member && mine {
        actions.push(RowAction::DisconnectMine);
    }
    if row["canRemove"] == true {
        actions.push(RowAction::Remove);
    }
    actions
}

/// The request for a row action other than [`RowAction::Share`] (a dialog)
/// and [`RowAction::Connect`] for plugins that need an API key (a form).
pub fn action_request(action: RowAction, row: &Value, snapshot: &Value, return_to: Value) -> Value {
    let tenant = snapshot["tenantId"].clone();
    let id = row["id"].clone();
    match action {
        RowAction::MakePersonal => json!({"action":"unshare","tenantId":tenant,"connectionId":id}),
        RowAction::Connect => json!({
            "action":"connect","tenantId":tenant,"pluginId":row["pluginId"],"label":row["label"],
            "requestId":uuid::Uuid::new_v4().to_string(),"returnTo":return_to,"workspacePluginId":id
        }),
        RowAction::DisconnectMine => json!({
            "action":"disconnect","tenantId":tenant,"connectionId":row["memberConnectionId"]
        }),
        RowAction::Remove => json!({"action":"disconnect","tenantId":tenant,"connectionId":id}),
        RowAction::Share => Value::Null,
    }
}

/// Names a shared plugin must not reuse: the snapshot's workspace plugins.
pub fn workspace_names(snapshot: &Value) -> Vec<String> {
    snapshot["connections"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["owner"] == "organization")
        .filter_map(|row| row["label"].as_str().map(str::to_owned))
        .collect()
}

/// The name of `tenant`, the workspace a plugin is added to, when the
/// snapshot lists it.
pub fn tenant_name(snapshot: &Value, tenant: &str) -> Option<String> {
    snapshot["tenants"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry["id"] == tenant)
        .and_then(|entry| entry["name"].as_str())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

/// The workspace's display name in a snapshot.
pub fn workspace_name(snapshot: &Value) -> String {
    let tenant = &snapshot["tenantId"];
    snapshot["tenants"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| &entry["id"] == tenant)
        .and_then(|entry| entry["name"].as_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("this workspace")
        .to_owned()
}

/// A service failure as dialog text: name problems get their own message.
pub fn share_error(error: &str) -> String {
    [
        PluginNameError::Required,
        PluginNameError::TooLong,
        PluginNameError::Generic,
        PluginNameError::Taken,
    ]
    .into_iter()
    .find(|name| error.contains(name.code()))
    .map(|name| name.message().to_owned())
    .unwrap_or_else(|| error.to_owned())
}

/// Opens the share dialog for a personal row of a workspace snapshot.
/// `on_event` receives the dialog's events; send a `Submit` request with
/// [`Menu::share_sent`](crate::plugin_detail::Menu) set, and call [`settle`]
/// once its reply has been applied.
pub fn open<T: 'static>(
    menu: &mut crate::plugin_detail::Menu,
    row: &Value,
    snapshot: &Value,
    colors: SetupColors,
    window: &mut Window,
    cx: &mut Context<T>,
    on_event: impl Fn(&mut T, &ShareEvent, &mut Context<T>) + 'static,
) {
    let dialog = cx.new(|cx| PluginShare::new(row, snapshot, colors, window, cx));
    menu.share_events =
        Some(cx.subscribe(&dialog, move |this, _, event, cx| on_event(this, event, cx)));
    menu.share = Some(dialog);
    menu.share_sent = false;
}

/// After the host applied the reply to a share request: a confirmed share
/// closes the dialog; a failure moves the host's notice into the dialog,
/// where the member can rename and try again.
pub fn settle(menu: &mut crate::plugin_detail::Menu, notice: &mut Option<String>, cx: &mut App) {
    if !std::mem::take(&mut menu.share_sent) {
        return;
    }
    let Some(dialog) = menu.share.clone() else {
        return;
    };
    match notice.take() {
        Some(error) => dialog.update(cx, |dialog, cx| dialog.fail(&error, cx)),
        None => {
            menu.share = None;
            menu.share_events = None;
        }
    }
}

/// Closes the dialog (Cancel or Escape).
pub fn close(menu: &mut crate::plugin_detail::Menu) {
    menu.share = None;
    menu.share_events = None;
    menu.share_sent = false;
}

pub enum ShareEvent {
    Cancel,
    /// A `share` request, already validated against the snapshot's names.
    Submit(Value),
}

/// "Share with workspace": a unique name and, for plugins that sign in, the
/// sign-in mode members use.
pub struct PluginShare {
    tenant: String,
    connection_id: String,
    workspace: String,
    existing: Vec<String>,
    name: Entity<InputState>,
    sign_in: PluginSignIn,
    pub busy: bool,
    error: Option<String>,
    colors: SetupColors,
    focus: FocusHandle,
    mode_focus: [FocusHandle; 2],
    cancel: FocusHandle,
    submit: FocusHandle,
    return_focus: Option<FocusHandle>,
    focus_on_mount: bool,
    _name: Subscription,
}
impl EventEmitter<ShareEvent> for PluginShare {}
impl PluginShare {
    pub fn new(
        row: &Value,
        snapshot: &Value,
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
        let label = row["label"].as_str().unwrap_or_default().to_owned();
        let name = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("Team Linear".to_owned());
            input.set_editor_style(style);
            input.set_value(&label, window, cx);
            input
        });
        let subscription = cx.subscribe(&name, |this, input, event: &InputEvent, cx| {
            match event {
                InputEvent::PressEnter { shift: false, .. } => this.submit(cx),
                InputEvent::Change => this.error = None,
                _ => {}
            }
            input.update(cx, |_, cx| cx.notify());
            cx.notify();
        });
        Self {
            tenant: snapshot["tenantId"].as_str().unwrap_or_default().to_owned(),
            connection_id: row["id"].as_str().unwrap_or_default().to_owned(),
            workspace: workspace_name(snapshot),
            existing: workspace_names(snapshot),
            name,
            sign_in: PluginSignIn::Shared,
            busy: false,
            error: None,
            colors,
            focus: cx.focus_handle(),
            mode_focus: std::array::from_fn(|_| cx.focus_handle()),
            cancel: cx.focus_handle(),
            submit: cx.focus_handle(),
            return_focus: window.focused(cx),
            focus_on_mount: true,
            _name: subscription,
        }
    }
    pub fn connection_id(&self) -> &str {
        &self.connection_id
    }
    /// Reflects whether the host's share request is in flight.
    pub fn sync(&mut self, busy: bool, cx: &mut Context<Self>) {
        if self.busy != busy {
            self.busy = busy;
            cx.notify();
        }
    }
    /// Shows a failure reported by the service (for example a name clash).
    pub fn fail(&mut self, error: &str, cx: &mut Context<Self>) {
        self.busy = false;
        self.error = Some(share_error(error));
        cx.notify();
    }
    pub fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let Some(focus) = self.return_focus.clone() {
            window.on_next_frame(move |window, cx| window.focus(&focus, cx));
        }
        cx.emit(ShareEvent::Cancel);
    }
    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let name = self.name.read(cx).value().to_string();
        match validate_workspace_plugin_name(&name, self.existing.iter().map(String::as_str)) {
            Ok(label) => {
                self.error = None;
                cx.emit(ShareEvent::Submit(json!({
                    "action":"share","tenantId":self.tenant,"connectionId":self.connection_id,
                    "label":label,"signIn":self.sign_in.as_str()
                })));
            }
            Err(error) => self.error = Some(error.message().into()),
        }
        cx.notify();
    }
}
impl Render for PluginShare {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.focus_on_mount {
            self.focus_on_mount = false;
            window.focus(&self.name.read(cx).focus_handle(cx), cx);
        }
        use crate::cloud_settings::kit;
        use crate::settings_style as st;
        let viewport = window.viewport_size();
        let c = self.colors;
        let busy = self.busy;
        let name_focus = self.name.read(cx).focus_handle(cx);
        let name = self.name.read(cx).value().to_string();
        // Live validation once the name is edited; service errors stay until
        // the next edit.
        let invalid =
            validate_workspace_plugin_name(&name, self.existing.iter().map(String::as_str))
                .err()
                .map(|error| error.message().to_owned());
        let message = self.error.clone().or(invalid);
        let modes = [
            (
                PluginSignIn::Shared,
                "Use my sign-in for everyone",
                "Teammates use it without seeing keys or tokens.",
            ),
            (
                PluginSignIn::Member,
                "Each member signs in",
                "Teammates connect their own account first.",
            ),
        ];
        let mode_handles = self.mode_focus.clone();
        let mut cards = div()
            .id("plugin-share-sign-in")
            .role(Role::RadioGroup)
            .aria_label("Sign-in")
            .flex()
            .gap(px(8.));
        for (index, (mode, title, detail)) in modes.into_iter().enumerate() {
            let selected = self.sign_in == mode;
            let handles = mode_handles.clone();
            cards = cards.child(
                div()
                    .id(("plugin-share-mode", index))
                    .role(Role::RadioButton)
                    .aria_label(title)
                    .aria_selected(selected)
                    .aria_toggled(if selected {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .track_focus(&self.mode_focus[index])
                    .tab_index(0)
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .p(px(kit::INSET))
                    .cursor_pointer()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if selected {
                        kit::accent()
                    } else {
                        crate::palette::rgb(crate::shell::BORDER).into()
                    })
                    .when(selected, |d| d.bg(kit::accent().opacity(0.06)))
                    .when(!selected, |d| {
                        d.hover(|d| d.bg(st::frame_bg().opacity(0.5)))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(st::title_text(title))
                            .when(selected, |d| {
                                d.child(
                                    crate::assets::icon("check")
                                        .size(px(12.))
                                        .text_color(kit::accent()),
                                )
                            }),
                    )
                    .child(st::description_text(detail))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.busy {
                            this.sign_in = mode;
                            cx.notify();
                        }
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                        let next = match event.keystroke.key.as_str() {
                            "up" | "down" | "left" | "right" => 1 - index,
                            "enter" | "space" => index,
                            _ => return,
                        };
                        if !this.busy {
                            this.sign_in = modes[next].0;
                            window.focus(&handles[next], cx);
                            cx.notify();
                        }
                        cx.stop_propagation();
                    })),
            );
        }
        let form = div()
            .id("plugin-share-dialog")
            .role(Role::Dialog)
            .aria_label("Share with workspace")
            .track_focus(&self.focus)
            .tab_group()
            .tab_stop(false)
            .flex_none()
            .w(px(460.).min(viewport.width - px(32.)))
            .max_h(viewport.height - px(32.))
            .overflow_y_scroll()
            .rounded(px(12.))
            .border_1()
            .border_color(st::card_border())
            .bg(st::card_bg())
            .shadow_lg()
            .text_color(c.text)
            .text_size(px(12.))
            .line_height(px(16.))
            .flex()
            .flex_col()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.cancel(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .line_height(px(20.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("Share with workspace"),
                                    )
                                    .child(kit::info_tip(
                                        "About sharing",
                                        "The plugin moves to the workspace. Its sign-in stays private: teammates never see keys or tokens. You can make it personal again.",
                                    )),
                            )
                            .child(st::description_text(format!(
                                "Everyone in {} can use it in their chats.",
                                self.workspace
                            ))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(st::title_text("Name"))
                            .child(
                                div()
                                    .id("plugin-share-name")
                                    .cursor_text()
                                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                        window.focus(&name_focus, cx)
                                    })
                                    .h(px(st::CONTROL_HEIGHT))
                                    .px(px(10.))
                                    .rounded(px(7.))
                                    .border_1()
                                    .border_color(if message.is_some() {
                                        st::destructive_text()
                                    } else {
                                        c.border
                                    })
                                    .bg(st::card_bg())
                                    .flex()
                                    .items_center()
                                    .child(self.name.clone()),
                            )
                            .child(match message {
                                Some(error) => div()
                                    .id("plugin-share-error")
                                    .role(Role::Alert)
                                    .text_size(px(11.))
                                    .text_color(st::destructive_text())
                                    .child(error)
                                    .into_any_element(),
                                None => st::description_text("Unique in this workspace.")
                                    .into_any_element(),
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(st::title_text("Sign-in"))
                            .child(cards),
                    ),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(st::card_border())
                    .bg(st::frame_bg())
                    .rounded_b(px(11.))
                    .px(px(12.))
                    .py(px(10.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(6.))
                    .child(
                        kit::quiet_button("plugin-share-cancel", "Cancel")
                            .track_focus(&self.cancel)
                            .when(busy, |d| d.opacity(0.5))
                            .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx))),
                    )
                    .child(
                        kit::primary_button(
                            "plugin-share-submit",
                            if busy { "Sharing…" } else { "Share" },
                            !busy,
                        )
                        .track_focus(&self.submit)
                        .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            );
        deferred(
            anchored()
                .anchor(Anchor::TopLeft)
                .position(point(px(0.), px(0.)))
                .child(
                    div()
                        .id("plugin-share-backdrop")
                        .w(viewport.width)
                        .h(viewport.height)
                        .p(px(16.))
                        .bg(black().opacity(0.32))
                        .flex()
                        .flex_col()
                        .items_center()
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(div().flex_1())
                        .child(form)
                        .child(div().flex_1().flex_grow(3.)),
                ),
        )
        .priority(3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;
    fn snapshot() -> Value {
        json!({"tenantId":"organization:team","canManage":false,
        "tenants":[{"id":"personal:me","kind":"personal","name":"Personal"},{"id":"organization:team","kind":"organization","name":"Acme"}],
        "connections":[
            {"id":"mine","pluginId":"linear","label":"Linear","owner":"user","state":"connected","tenantId":"personal:me","canShare":true,"canRemove":true},
            {"id":"local-1","pluginId":"local-1","label":"Files","owner":"user","state":"connected","tenantId":"personal:me","canShare":true},
            {"id":"shared","pluginId":"notion","label":"Team Notion","owner":"organization","state":"connected","signIn":"shared","sharedBy":{"membershipId":"m","name":"Ada"},"canUnshare":true},
            {"id":"each","pluginId":"github","label":"GitHub","owner":"organization","state":"needs-auth","signIn":"member","canRemove":true},
            {"id":"each-mine","pluginId":"slack","label":"Slack","owner":"organization","state":"connected","signIn":"member","memberConnectionId":"own"},
            {"id":"left","pluginId":"drive","label":"Drive","owner":"organization","state":"needs-auth","signIn":"shared","shadowed":true}
        ]})
    }
    fn row(id: &str) -> Value {
        snapshot()["connections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id)
            .unwrap()
            .clone()
    }
    #[test]
    fn row_requests_target_the_workspace_and_name_the_plugin() {
        let snapshot = snapshot();
        let connect = action_request(
            RowAction::Connect,
            &row("each"),
            &snapshot,
            json!({"kind":"web"}),
        );
        assert_eq!(connect["workspacePluginId"], "each");
        assert_eq!(connect["tenantId"], "organization:team");
        assert_eq!(
            action_request(
                RowAction::DisconnectMine,
                &row("each-mine"),
                &snapshot,
                Value::Null
            )["connectionId"],
            "own"
        );
        assert_eq!(
            action_request(
                RowAction::MakePersonal,
                &row("shared"),
                &snapshot,
                Value::Null
            )["action"],
            "unshare"
        );
        assert_eq!(workspace_names(&snapshot).len(), 4);
        assert_eq!(workspace_name(&snapshot), "Acme");
        assert_eq!(
            share_error("Plugin request failed (plugin_name_taken)."),
            PluginNameError::Taken.message()
        );
        assert_eq!(share_error("offline"), "offline");
    }
    #[test]
    fn reconnect_state_explains_missing_access() {
        assert_eq!(row_detail(&row("each")), Some("Reconnect to grant access"));
    }
    #[test]
    fn badges_read_only_you_or_shared_and_never_personal() {
        assert_eq!(owner_badge(&row("mine")), "Only you");
        assert_eq!(owner_badge(&row("shared")), "Shared by Ada");
        assert_eq!(owner_badge(&row("each")), "Shared");
        for row in snapshot()["connections"].as_array().unwrap() {
            assert!(!owner_badge(row).contains("Personal"), "{row}");
            assert!(
                !row_detail(row).is_some_and(|detail| detail.contains("personal")),
                "{row}"
            );
        }
    }
    #[test]
    fn personal_plugins_listed_in_a_workspace_say_they_are_not_used_there() {
        assert_eq!(
            row_detail(&row("mine")),
            Some("Not used in this workspace's chats until you share it")
        );
        // A plugin on this computer still runs in this computer's chats.
        assert_eq!(row_detail(&row("local-1")), None);
        assert_eq!(
            row_detail(&row("left")),
            Some("A plugin on this computer with this name is used instead")
        );
    }
}
