//! Share a cloud chat inside its organization workspace.
//!
//! The entity renders the header's Share button and its popover. Hosts
//! transport [`Request`]s to the engine and hand replies back through
//! [`ChatSharing::receive`]; replies are fenced on the request id, the
//! account, the organization and the chat's cloud workspace.
use crate::input::TextInput;
use crate::cloud_settings::kit::{self, Tone};
use crate::palette::rgb;
use crate::settings_style as s;
use crate::shell::{MUTED, TEXT};
use crate::tooltip::TooltipExt;
pub use crate::workspace_team::Request;
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use std::rc::Rc;

/// Read a chat's sharing policy.
pub const SHARING: &str = zuse_protocol::methods::CLOUD_CHAT_SHARING;
/// Replace a chat's sharing policy (creator only).
pub const SHARING_UPDATE: &str = zuse_protocol::methods::CLOUD_CHAT_SHARING_UPDATE;
const REVISION_CONFLICT: &str = "chat_sharing_revision_conflict";
/// Width the header reserves for the Share button.
pub const BUTTON_WIDTH: f32 = 68.;
const POPOVER_WIDTH: f32 = 380.;

/// The cloud chat the popover manages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub account: String,
    pub organization: String,
    /// The chat's cloud workspace (`api_cloud_workspaces` id).
    pub workspace_id: String,
    pub chat_id: String,
}

impl Target {
    /// Conversation deep link copied by "Copy link".
    pub fn link(&self) -> String {
        format!(
            "zuse://open/chat/{}?workspace={}",
            encode(&self.chat_id),
            encode(&self.workspace_id)
        )
    }
}

fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// What the header shows for the selected chat.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Subject {
    /// No chat, or not signed in to an organization workspace.
    #[default]
    Hidden,
    /// A chat that lives on one device: the button shows, disabled.
    Local,
    Cloud(Target),
}

/// Sidebar presentation of a chat-list row's `sharing` object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowSharing {
    pub tooltip: String,
    /// Set when the signed-in member may only read this chat.
    pub view_only_note: Option<String>,
}

/// Badge and read-only state for a cloud chat-list row, if it is shared.
pub fn row_sharing(row: &Value) -> Option<RowSharing> {
    let sharing = &row["sharing"];
    if sharing["shared"] != true {
        return None;
    }
    let creator = sharing["creatorDisplayName"]
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    let yours = sharing["canManage"] == true || sharing["isCreator"] == true;
    let tooltip = match creator {
        Some(name) if !yours => format!("Shared by {name}"),
        _ => "Shared chat".to_owned(),
    };
    let view_only_note = (sharing["yourPermission"] == "view" && !yours).then(|| {
        format!(
            "View only — {} shared this chat with read access",
            creator.unwrap_or("The creator")
        )
    });
    Some(RowSharing {
        tooltip,
        view_only_note,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Read,
    Update,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Menu {
    Grant(String),
    Audience,
    Permission,
}

pub struct ChatSharing {
    subject: Subject,
    data: Value,
    pending: Option<(u64, Kind)>,
    sequence: u64,
    error: Option<String>,
    note: Option<String>,
    open: bool,
    menu: Option<Menu>,
    /// Position of the press that dismissed the popover, so the same press
    /// landing on the Share button does not reopen it.
    dismissed_at: Option<Point<Pixels>>,
    copied: Option<u64>,
    query: Entity<TextInput>,
    _query_events: Subscription,
}

impl EventEmitter<Request> for ChatSharing {}

impl ChatSharing {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| TextInput::new("Add people", window, cx));
        let _query_events = cx.observe(&query, |_, _, cx| cx.notify());
        Self {
            subject: Subject::Hidden,
            data: Value::Null,
            pending: None,
            sequence: 0,
            error: None,
            note: None,
            open: false,
            menu: None,
            dismissed_at: None,
            copied: None,
            query,
            _query_events,
        }
    }

    pub fn subject(&self) -> &Subject {
        &self.subject
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Point the control at the selected chat. A different chat or scope
    /// retires the loaded policy, any in-flight reply and the search draft.
    pub fn set_subject(&mut self, subject: Subject, cx: &mut Context<Self>) {
        if self.subject == subject {
            return;
        }
        self.subject = subject;
        self.data = Value::Null;
        self.pending = None;
        self.error = None;
        self.note = None;
        self.open = false;
        self.menu = None;
        self.copied = None;
        self.dismissed_at = None;
        self.query
            .update(cx, |input, cx| input.set_value(String::new(), cx));
        cx.notify();
    }

    fn target(&self) -> Option<&Target> {
        match &self.subject {
            Subject::Cloud(target) => Some(target),
            _ => None,
        }
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.open {
            self.close(cx);
        } else {
            self.open_popover(cx);
        }
    }

    pub fn open_popover(&mut self, cx: &mut Context<Self>) {
        if self.target().is_none() {
            return;
        }
        self.open = true;
        self.menu = None;
        self.note = None;
        self.error = None;
        // Always show the current policy; another member may have changed it.
        self.pending = None;
        self.send(Kind::Read, SHARING, json!({}), cx);
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.menu = None;
        cx.notify();
    }

    fn send(
        &mut self,
        kind: Kind,
        method: &'static str,
        mut params: Value,
        cx: &mut Context<Self>,
    ) {
        if self.pending.is_some() {
            return;
        }
        let Some(target) = self.target() else {
            return;
        };
        params["workspaceId"] = json!(target.workspace_id);
        params["expectedAccountId"] = json!(target.account);
        params["expectedOrganizationId"] = json!(target.organization);
        self.sequence = self.sequence.wrapping_add(1);
        self.pending = Some((self.sequence, kind));
        self.error = None;
        cx.emit(Request {
            id: self.sequence,
            method,
            params,
        });
        cx.notify();
    }

    pub fn receive(&mut self, id: u64, result: Result<Value, String>, cx: &mut Context<Self>) {
        let Some((expected, kind)) = self.pending else {
            return;
        };
        if expected != id {
            return;
        }
        self.pending = None;
        let value = match result {
            Ok(value) => value,
            Err(error) => {
                if kind == Kind::Update && error.contains(REVISION_CONFLICT) {
                    self.note = Some("Sharing changed elsewhere. Showing the latest.".into());
                    self.send(Kind::Read, SHARING, json!({}), cx);
                    return;
                }
                self.error = Some(friendly_error(&error));
                cx.notify();
                return;
            }
        };
        let Some(target) = self.target() else {
            return;
        };
        let data = &value["data"];
        if value["accountId"] != target.account.as_str()
            || value["organizationId"] != target.organization.as_str()
            || data["workspaceId"] != target.workspace_id.as_str()
        {
            self.error = Some("Workspace changed. Reopen Share to continue.".into());
            cx.notify();
            return;
        }
        if !data["revision"].is_u64() || !data["audience"].is_string() {
            self.error = Some("Could not read this chat's sharing settings.".into());
            cx.notify();
            return;
        }
        self.data = data.clone();
        if kind == Kind::Update {
            self.query
                .update(cx, |input, cx| input.set_value(String::new(), cx));
        }
        let placeholder = if self.candidates().is_empty() {
            "No people to add"
        } else {
            "Add people"
        };
        self.query.update(cx, |input, cx| {
            input.set_placeholder(placeholder.into(), cx)
        });
        cx.notify();
    }

    fn can_manage(&self) -> bool {
        self.data["canManage"] == true
    }

    fn audience(&self) -> &str {
        self.data["audience"].as_str().unwrap_or("private")
    }

    fn permission(&self) -> &str {
        self.data["permission"].as_str().unwrap_or("view")
    }

    fn grants(&self) -> Vec<(String, String)> {
        self.data["grants"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|grant| {
                Some((
                    grant["membershipId"].as_str()?.to_owned(),
                    grant["permission"].as_str().unwrap_or("view").to_owned(),
                ))
            })
            .collect()
    }

    /// Someone besides the creator can write: a Write grant, or Write for
    /// everyone in the workspace.
    fn write_shared(&self) -> bool {
        (self.audience() == "organization" && self.permission() == "edit")
            || self.grants().iter().any(|(_, permission)| permission == "edit")
    }
    fn candidates(&self) -> Vec<Value> {
        self.data["candidates"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    /// Apply a full policy. The idempotency key is derived from the chat, the
    /// revision it was read at and the requested policy, so a retried intent
    /// reuses its key while a different change gets a new one.
    fn update(
        &mut self,
        audience: &str,
        permission: &str,
        grants: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        if !self.can_manage() || self.pending.is_some() {
            return;
        }
        let Some(target) = self.target() else {
            return;
        };
        let Some(revision) = self.data["revision"].as_u64() else {
            return;
        };
        let grants: Vec<Value> = grants
            .into_iter()
            .map(|(id, permission)| json!({"membershipId":id,"permission":permission}))
            .collect();
        let desired = json!({"audience":audience,"permission":permission,"grants":grants});
        let key = format!(
            "chat-sharing:{}:{revision}:{:016x}",
            target.workspace_id,
            fnv(desired.to_string().as_bytes())
        );
        self.note = None;
        self.send(
            Kind::Update,
            SHARING_UPDATE,
            json!({
                "audience": audience,
                "permission": permission,
                "grants": grants,
                "expectedRevision": revision,
                "idempotencyKey": key,
            }),
            cx,
        );
    }

    fn add_grant(&mut self, membership: String, cx: &mut Context<Self>) {
        let mut grants = self.grants();
        if grants.iter().any(|(id, _)| *id == membership) {
            return;
        }
        grants.push((membership, "view".into()));
        let (audience, permission) = (self.audience().to_owned(), self.permission().to_owned());
        self.update(&audience, &permission, grants, cx);
    }

    fn set_grant(&mut self, membership: &str, permission: Option<&str>, cx: &mut Context<Self>) {
        let mut grants = self.grants();
        match permission {
            Some(permission) => grants
                .iter_mut()
                .filter(|(id, _)| id == membership)
                .for_each(|grant| grant.1 = permission.to_owned()),
            None => grants.retain(|(id, _)| id != membership),
        }
        let (audience, general) = (self.audience().to_owned(), self.permission().to_owned());
        self.update(&audience, &general, grants, cx);
    }

    fn set_general(&mut self, audience: &str, permission: &str, cx: &mut Context<Self>) {
        let grants = self.grants();
        self.update(audience, permission, grants, cx);
    }

    fn copy_link(&mut self, cx: &mut Context<Self>) {
        let Some(link) = self.target().map(Target::link) else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(link));
        self.sequence = self.sequence.wrapping_add(1);
        let generation = self.sequence;
        self.copied = Some(generation);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1600))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.copied == Some(generation) {
                    this.copied = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

fn friendly_error(error: &str) -> String {
    if error.contains("chat_sharing_forbidden") {
        "Only the person who started this chat can change who has access.".into()
    } else if error.contains("chat_sharing_member_invalid") {
        "That person can't be added. They may have left the workspace.".into()
    } else {
        error.to_owned()
    }
}

fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325u64, |hash, byte| {
        (hash ^ *byte as u64).wrapping_mul(0x100000001b3)
    })
}

/// Shown to the creator whenever someone else has Write access. Warning only:
/// sending runs on the creator's computer, with the creator's personal
/// secrets and connections.
pub(crate) const WRITE_WARNING: &str =
    "People with Write access can use your personal secrets and connections on this computer.";

fn access_label(permission: &str) -> &'static str {
    if permission == "edit" {
        "Write"
    } else {
        "Read"
    }
}

fn avatar(seed: &str, label: &str) -> Div {
    crate::workspace_team::avatar(seed, label, 24.)
}

fn heading(text: &'static str) -> Div {
    div()
        .px(px(12.))
        .pt(px(8.))
        .pb(px(2.))
        .text_size(px(11.))
        .text_color(rgb(MUTED))
        .child(text)
}

fn separator() -> Div {
    div().h(px(1.)).my(px(6.)).bg(s::card_border())
}

fn person(seed: &str, name: &str, email: &str) -> Div {
    let title = if name.is_empty() { email } else { name };
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .flex_1()
        .min_w_0()
        .child(avatar(seed, title))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(s::title_text(title.to_owned()).truncate())
                .when(!name.is_empty() && !email.is_empty(), |stack| {
                    stack.child(s::description_text(email.to_owned()).truncate())
                }),
        )
}

fn row() -> Div {
    div()
        .min_h(px(40.))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(8.))
}

fn contain_activation(event: &KeyDownEvent, _: &mut Window, cx: &mut App) {
    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
        cx.stop_propagation();
    }
}

type Choose = Rc<dyn Fn(&mut ChatSharing, &'static str, &mut Context<ChatSharing>)>;
type Remove = Rc<dyn Fn(&mut ChatSharing, &mut Context<ChatSharing>)>;

/// One select's contents: what it's called, its options and, for a
/// person, how to remove them.
struct SelectSpec {
    id: SharedString,
    key: Menu,
    current: String,
    label: String,
    width: f32,
    options: Vec<(&'static str, String, &'static str)>,
    choose: Choose,
    remove: Option<Remove>,
}

impl ChatSharing {
    fn button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let enabled = matches!(self.subject, Subject::Cloud(_));
        let base = div()
            .id("chat-share-button")
            .role(Role::Button)
            .aria_label("Share")
            .aria_expanded(self.open)
            .w(px(BUTTON_WIDTH))
            .h(px(26.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(5.))
            .rounded(px(7.))
            .text_size(px(12.))
            .text_color(rgb(TEXT))
            .child(
                crate::assets::icon("users-group-rounded")
                    .size(px(14.))
                    .text_color(rgb(MUTED)),
            )
            .child("Share");
        if !enabled {
            return base.opacity(0.45).tip("Only cloud chats can be shared");
        }
        base.tab_index(0)
            .cursor_pointer()
            .when(self.open, |button| button.bg(s::frame_bg()))
            .hover(|button| button.bg(s::frame_bg()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    if this.dismissed_at.take() == Some(event.position) {
                        return;
                    }
                    this.toggle(cx);
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "enter" | "space" if !event.is_held => this.toggle(cx),
                    "escape" if this.open => this.close(cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
    }

    /// The same select the Workspace page uses for member roles. Readers
    /// get plain text.
    fn select(&self, spec: SelectSpec, enabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let SelectSpec {
            id,
            key,
            current,
            label,
            width,
            options,
            choose,
            remove,
        } = spec;
        if !enabled {
            return s::description_text(label).flex_none().into_any_element();
        }
        let open = self.menu.as_ref() == Some(&key);
        let toggle = key.clone();
        let mut select = div().relative().flex_none().child(
            kit::select_trigger(id.clone(), label, open)
                .w(px(width))
                .on_key_down(contain_activation)
                .when(self.pending.is_some(), |v| v.opacity(0.6))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = if this.menu.as_ref() == Some(&toggle) {
                        None
                    } else {
                        Some(toggle.clone())
                    };
                    cx.notify();
                })),
        );
        if !open {
            return select.into_any_element();
        }
        let mut menu = kit::menu_surface()
            .id(SharedString::from(format!("{id}-menu")))
            .role(Role::Menu)
            .w(px(240.));
        for (value, text, description) in options {
            let selected = value == current;
            let choose = choose.clone();
            menu = menu.child(
                kit::select_option(
                    SharedString::from(format!("{id}-{value}")),
                    text,
                    description,
                    selected,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = None;
                    if !selected {
                        choose(this, value, cx);
                    }
                    cx.notify();
                })),
            );
        }
        if let Some(remove) = remove {
            menu = menu.child(kit::menu_separator()).child(
                kit::menu_item(
                    SharedString::from(format!("{id}-remove")),
                    "close-circle",
                    "Remove access",
                    true,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = None;
                    remove(this, cx);
                    cx.notify();
                })),
            );
        }
        let dismiss = cx.entity().downgrade();
        let menu = menu.on_mouse_down_out(move |_, _, cx| {
            let _ = dismiss.update(cx, |this, cx| {
                this.menu = None;
                cx.notify();
            });
        });
        select = select.child(
            div().absolute().bottom_0().right_0().size_0().child(
                deferred(
                    anchored()
                        .anchor(Anchor::TopRight)
                        .offset(point(px(0.), px(4.)))
                        .snap_to_window_with_margin(px(8.))
                        .child(menu),
                )
                .priority(4),
            ),
        );
        select.into_any_element()
    }

    fn access_options() -> Vec<(&'static str, String, &'static str)> {
        vec![
            ("view", "Read".into(), "Can read the chat."),
            ("edit", "Write".into(), "Can also send messages."),
        ]
    }

    fn suggestions(&self, cx: &mut Context<Self>) -> Option<Div> {
        let query = self.query.read(cx).value(cx).trim().to_lowercase();
        if query.is_empty() {
            return None;
        }
        let matches: Vec<Value> = self
            .candidates()
            .into_iter()
            .filter(|candidate| {
                ["displayName", "email"].iter().any(|key| {
                    candidate[*key]
                        .as_str()
                        .is_some_and(|text| text.to_lowercase().contains(&query))
                })
            })
            .take(6)
            .collect();
        let mut list = div().flex().flex_col().px(px(6.)).pt(px(4.));
        if matches.is_empty() {
            return Some(list.child(
                row().px(px(6.)).child(s::description_text("No matching people in this workspace")),
            ));
        }
        for (index, candidate) in matches.into_iter().enumerate() {
            let Some(id) = candidate["membershipId"].as_str().map(str::to_owned) else {
                continue;
            };
            let name = candidate["displayName"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let email = candidate["email"].as_str().unwrap_or_default().to_owned();
            list = list.child(
                row()
                    .id(("chat-share-candidate", index))
                    .role(Role::ListBoxOption)
                    .aria_label(if name.is_empty() {
                        email.clone()
                    } else {
                        name.clone()
                    })
                    .tab_index(0)
                    .px(px(6.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|row| row.bg(s::frame_bg()))
                    .child(person(&id, &name, &email))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(11.))
                            .text_color(rgb(MUTED))
                            .child(crate::assets::icon("plus").size(px(12.)))
                            .child("Add"),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.add_grant(id.clone(), cx))),
            );
        }
        Some(list)
    }

    fn popover(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let manage = self.can_manage();
        let busy = self.pending.is_some();
        let mut panel = kit::menu_surface()
            .id("chat-share-popover")
            .role(Role::Dialog)
            .aria_label("Share")
            .w(px(POPOVER_WIDTH))
            .max_h(px(620.))
            .p(px(0.))
            .py(px(6.))
            .rounded(px(s::FRAME_RADIUS))
            .overflow_hidden()
            .child(
                div()
                    .px(px(12.))
                    .pt(px(4.))
                    .pb(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .child("Share"),
                    )
                    .when(busy && !self.data.is_null(), |row| {
                        row.child(kit::pill("Saving", Tone::Progress))
                    }),
            );
        if self.data.is_null() {
            let body = if let Some(error) = &self.error {
                row()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(s::destructive_text())
                            .child(error.clone()),
                    )
                    .child(
                        kit::quiet_button("chat-share-retry", "Retry")
                            .on_click(cx.listener(|this, _, _, cx| this.open_popover(cx))),
                    )
            } else {
                row().child(s::description_text("Loading…"))
            };
            return panel.child(body);
        }
        let creator = &self.data["creator"];
        let creator_name = creator["displayName"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let creator_email = creator["email"].as_str().unwrap_or_default().to_owned();
        let creator_id = creator["membershipId"]
            .as_str()
            .unwrap_or("creator")
            .to_owned();
        if manage {
            panel = panel
                .child(
                    div().px(px(12.)).child(
                        s::field()
                            .w_full()
                            .child(div().flex_1().min_w_0().child(self.query.clone())),
                    ),
                )
                .children(self.suggestions(cx));
        } else {
            let mine = self.data["yourPermission"].as_str().unwrap_or("view");
            let shared_by = if creator_name.is_empty() {
                creator_email.clone()
            } else {
                creator_name.clone()
            };
            panel = panel.child(
                row()
                    .min_h(px(0.))
                    .pb(px(4.))
                    .child(kit::pill(
                        if mine == "edit" { "You can write" } else { "You can read" },
                        Tone::Neutral,
                    ))
                    .when(!shared_by.is_empty(), |row| {
                        row.child(s::description_text(format!("Shared by {shared_by}")).truncate())
                    }),
            );
        }
        let mut people = div()
            .flex()
            .flex_col()
            .child(heading("People with access"))
            .child(
                row()
                    .child(person(&creator_id, &creator_name, &creator_email))
                    .child(s::description_text("Owner").flex_none()),
            );
        let grants = self.data["grants"].as_array().cloned().unwrap_or_default();
        for (index, grant) in grants.iter().enumerate() {
            let Some(id) = grant["membershipId"].as_str().map(str::to_owned) else {
                continue;
            };
            let name = grant["displayName"].as_str().unwrap_or_default().to_owned();
            let email = grant["email"].as_str().unwrap_or_default().to_owned();
            let current = grant["permission"].as_str().unwrap_or("view").to_owned();
            let target = id.clone();
            let choose: Choose =
                Rc::new(move |this, value, cx| this.set_grant(&target, Some(value), cx));
            let removed = id.clone();
            let remove: Remove = Rc::new(move |this, cx| this.set_grant(&removed, None, cx));
            people = people.child(
                row().child(person(&id, &name, &email)).child(self.select(
                    SelectSpec {
                        id: SharedString::from(format!("chat-share-grant-{index}")),
                        key: Menu::Grant(id.clone()),
                        label: access_label(&current).into(),
                        current,
                        width: 84.,
                        options: Self::access_options(),
                        choose,
                        remove: Some(remove),
                    },
                    manage,
                    cx,
                )),
            );
        }
        panel = panel.child(people);

        let workspace = self.data["workspaceName"]
            .as_str()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or("your workspace")
            .to_owned();
        let audience = self.audience().to_owned();
        let permission = self.permission().to_owned();
        let organization = audience == "organization";
        let everyone = format!("Everyone at {workspace}");
        let general_permission = permission.clone();
        let choose_audience: Choose =
            Rc::new(move |this, value, cx| this.set_general(value, &general_permission, cx));
        let general_audience = audience.clone();
        let choose_permission: Choose =
            Rc::new(move |this, value, cx| this.set_general(&general_audience, value, cx));
        panel = panel
            .child(separator())
            .child(heading("General access"))
            .child(
                row()
                    .child(kit::icon_tile(
                        if organization { "globe" } else { "eye-closed" },
                        24.,
                    ))
                    .child(div().flex_1().min_w_0().flex().child(self.select(
                        SelectSpec {
                            id: "chat-share-audience".into(),
                            key: Menu::Audience,
                            current: audience.clone(),
                            label: if organization {
                                everyone.clone()
                            } else {
                                "Only people added".into()
                            },
                            width: 190.,
                            options: vec![
                                ("private", "Only people added".into(), "Nobody else sees it."),
                                ("organization", everyone, "Everyone in the workspace."),
                            ],
                            choose: choose_audience,
                            remove: None,
                        },
                        manage,
                        cx,
                    )))
                    .when(organization, |row| {
                        row.child(self.select(
                            SelectSpec {
                                id: "chat-share-permission".into(),
                                key: Menu::Permission,
                                current: permission.clone(),
                                label: access_label(&permission).into(),
                                width: 84.,
                                options: Self::access_options(),
                                choose: choose_permission,
                                remove: None,
                            },
                            manage,
                            cx,
                        ))
                    }),
            );
        if manage && self.write_shared() {
            panel = panel.child(
                div()
                    .id("chat-share-write-warning")
                    .role(Role::Status)
                    .mx(px(12.))
                    .mt(px(4.))
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .child(
                        crate::assets::icon("danger-triangle")
                            .size(px(12.))
                            .mt(px(2.))
                            .flex_none()
                            .text_color(rgb(MUTED)),
                    )
                    .child(s::description_text(WRITE_WARNING).flex_1().min_w_0()),
            );
        }
        if let Some(text) = self.error.clone().or_else(|| self.note.clone()) {
            let error = self.error.is_some();
            panel = panel.child(
                div()
                    .mx(px(12.))
                    .mt(px(4.))
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(if error {
                        s::destructive_text()
                    } else {
                        rgb(MUTED).into()
                    })
                    .child(text),
            );
        }
        let copied = self.copied.is_some();
        panel.child(separator()).child(
            div().px(px(6.)).child(
                kit::menu_item(
                    "chat-share-copy-link",
                    if copied { "check" } else { "copy" },
                    if copied { "Copied" } else { "Copy link" },
                    false,
                )
                .on_key_down(contain_activation)
                .on_click(cx.listener(|this, _, _, cx| this.copy_link(cx))),
            ),
        )
    }
}

impl Render for ChatSharing {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.subject == Subject::Hidden {
            return div().into_any_element();
        }
        let button = self.button(cx);
        let mut root = div().relative().flex_none().child(button);
        if self.open && self.target().is_some() {
            let dismiss = cx.entity().downgrade();
            let popover = self
                .popover(cx)
                .on_mouse_down_out(move |event: &MouseDownEvent, _, cx| {
                    let position = event.position;
                    let _ = dismiss.update(cx, |this, cx| {
                        // A press inside an open select's menu is outside
                        // this panel; that menu handles it.
                        if this.menu.is_some() {
                            return;
                        }
                        this.open = false;
                        this.dismissed_at = Some(position);
                        cx.notify();
                    });
                })
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        if this.menu.take().is_none() {
                            this.open = false;
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }
                }));
            root = root.child(
                div().absolute().bottom_0().right_0().size_0().child(
                    deferred(
                        anchored()
                            .anchor(Anchor::TopRight)
                            .snap_to_window_with_margin(px(8.))
                            .child(popover.mt(px(6.))),
                    )
                    .priority(3),
                ),
            );
        }
        root.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;

    fn target() -> Target {
        Target {
            account: "alice".into(),
            organization: "team".into(),
            workspace_id: "computer-1".into(),
            chat_id: "chat-1".into(),
        }
    }

    fn reply(workspace: &str, revision: u64, grants: Value) -> Value {
        json!({"accountId":"alice","organizationId":"team","data":{
            "workspaceId":workspace,"audience":"private","permission":"view","revision":revision,
            "canManage":true,"yourPermission":"edit","workspaceName":"Acme",
            "creator":{"membershipId":"owner","displayName":"Alice","email":"alice@example.test"},
            "grants":grants,
            "candidates":[{"membershipId":"member","displayName":"Chen Wei","email":"chen@example.test"}]
        }})
    }

    #[test]
    fn link_and_row_presentation() {
        assert_eq!(
            target().link(),
            "zuse://open/chat/chat-1?workspace=computer-1"
        );
        assert!(row_sharing(&json!({"sharing":{"shared":false}})).is_none());
        let shared = row_sharing(&json!({"sharing":{"shared":true,"yourPermission":"view",
            "creatorDisplayName":"Bruno Silva","audience":"organization"}}))
        .unwrap();
        assert_eq!(shared.tooltip, "Shared by Bruno Silva");
        assert_eq!(
            shared.view_only_note.as_deref(),
            Some("View only — Bruno Silva shared this chat with read access")
        );
        let edit = row_sharing(&json!({"sharing":{"shared":true,"yourPermission":"edit",
            "creatorDisplayName":"Bruno Silva"}}))
        .unwrap();
        assert!(edit.view_only_note.is_none());
    }

    #[gpui::test]
    fn chat_sharing_requests_are_scoped_and_replies_fenced(cx: &mut TestAppContext) {
        cx.update(crate::initialize);
        let window = cx.add_window(|window, cx| ChatSharing::new(window, cx));
        window
            .update(cx, |card, _, cx| {
                // Local chats never request anything.
                card.set_subject(Subject::Local, cx);
                card.open_popover(cx);
                assert!(card.pending.is_none());
                assert!(!card.open);

                card.set_subject(Subject::Cloud(target()), cx);
                card.open_popover(cx);
                let (read, kind) = card.pending.unwrap();
                assert_eq!(kind, Kind::Read);
                // A reply for another chat in the same scope is refused.
                card.receive(read, Ok(reply("computer-2", 1, json!([]))), cx);
                assert!(card.data.is_null());
                assert!(card.error.is_some());

                card.open_popover(cx);
                let read = card.pending.unwrap().0;
                // Stale ids are ignored entirely.
                card.receive(read.wrapping_add(10), Ok(reply("computer-1", 1, json!([]))), cx);
                assert!(card.pending.is_some());
                card.receive(read, Ok(reply("computer-1", 1, json!([]))), cx);
                assert_eq!(card.data["revision"], 1);

                // Picking a candidate adds a Read grant against the read revision.
                card.add_grant("member".into(), cx);
                let (update, kind) = card.pending.unwrap();
                assert_eq!(kind, Kind::Update);
                // Conflicts reload and leave a short note.
                card.receive(update, Err("chat_sharing_revision_conflict: stale".into()), cx);
                assert!(card.note.is_some());
                let (reload, kind) = card.pending.unwrap();
                assert_eq!(kind, Kind::Read);
                card.receive(reload, Ok(reply("computer-1", 2, json!([]))), cx);
                card.add_grant("member".into(), cx);
                card.receive(
                    card.pending.unwrap().0,
                    Ok(reply(
                        "computer-1",
                        3,
                        json!([{"membershipId":"member","permission":"view","displayName":"Chen Wei","email":"chen@example.test"}]),
                    )),
                    cx,
                );
                assert_eq!(card.grants(), vec![("member".into(), "view".into())]);
                // Read access alone needs no warning about personal secrets.
                assert!(!card.write_shared());

                // Switching scope retires everything, including in-flight replies.
                card.set_grant("member", Some("edit"), cx);
                let late = card.pending.unwrap().0;
                card.set_subject(
                    Subject::Cloud(Target {
                        organization: "other".into(),
                        ..target()
                    }),
                    cx,
                );
                assert!(card.data.is_null() && card.pending.is_none() && !card.open);
                card.receive(late, Ok(reply("computer-1", 4, json!([]))), cx);
                assert!(card.data.is_null());
            })
            .unwrap();
    }

    #[gpui::test]
    fn chat_sharing_update_carries_revision_and_a_stable_intent_key(cx: &mut TestAppContext) {
        cx.update(crate::initialize);
        let window = cx.add_window(|window, cx| ChatSharing::new(window, cx));
        let requests = std::rc::Rc::new(std::cell::RefCell::new(Vec::<Value>::new()));
        let sink = requests.clone();
        window
            .update(cx, |card, _, cx| {
                cx.subscribe_self(move |_, request: &Request, _| {
                    let mut params = request.params.clone();
                    params["method"] = json!(request.method);
                    sink.borrow_mut().push(params);
                })
                .detach();
                card.set_subject(Subject::Cloud(target()), cx);
                card.open_popover(cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |card, _, cx| {
                let read = card.pending.unwrap().0;
                card.receive(read, Ok(reply("computer-1", 7, json!([]))), cx);
                card.set_general("organization", "edit", cx);
                let first = card.pending.unwrap().0;
                card.receive(first, Err("network".into()), cx);
                assert!(card.error.is_some());
                // Retrying the same intent reuses its key.
                card.set_general("organization", "edit", cx);
                let retry = card.pending.unwrap().0;
                card.receive(retry, Err("network".into()), cx);
                card.set_general("organization", "view", cx);
            })
            .unwrap();
        cx.run_until_parked();
        let requests = requests.borrow();
        assert_eq!(requests[0]["method"], SHARING);
        assert_eq!(requests[0]["workspaceId"], "computer-1");
        assert_eq!(requests[0]["expectedAccountId"], "alice");
        assert_eq!(requests[0]["expectedOrganizationId"], "team");
        assert_eq!(requests[1]["method"], SHARING_UPDATE);
        assert_eq!(requests[1]["expectedRevision"], 7);
        assert_eq!(requests[1]["audience"], "organization");
        assert_eq!(requests[1]["permission"], "edit");
        assert_eq!(requests[1]["idempotencyKey"], requests[2]["idempotencyKey"]);
        assert_ne!(requests[1]["idempotencyKey"], requests[3]["idempotencyKey"]);
    }

    #[gpui::test]
    fn chat_sharing_popover_renders_for_creators_and_readers(cx: &mut TestAppContext) {
        cx.update(crate::initialize);
        let window = cx.add_window(|window, cx| ChatSharing::new(window, cx));
        let grants = json!([{"membershipId":"admin","permission":"edit","displayName":"Bruno Silva","email":"bruno@example.test"}]);
        window
            .update(cx, |card, _, cx| {
                card.set_subject(Subject::Cloud(target()), cx);
                card.open_popover(cx);
                let read = card.pending.unwrap().0;
                let mut value = reply("computer-1", 1, grants.clone());
                value["data"]["audience"] = json!("organization");
                card.receive(read, Ok(value), cx);
                // A Write grant warns the creator; so does Write for everyone.
                assert!(card.write_shared());
                card.data["grants"] = json!([]);
                assert!(!card.write_shared());
                card.data["permission"] = json!("edit");
                assert!(card.write_shared());
                card.data["permission"] = json!("view");
                card.data["grants"] = grants.clone();
                card.menu = Some(Menu::Grant("admin".into()));
            })
            .unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.update(|window, cx| window.draw(cx).clear());
        window
            .update(&mut visual, |card, _, cx| {
                card.menu = None;
                card.data["canManage"] = json!(false);
                card.data["yourPermission"] = json!("view");
                cx.notify();
            })
            .unwrap();
        visual.update(|window, cx| window.draw(cx).clear());
        window
            .update(&mut visual, |card, _, cx| {
                card.set_subject(Subject::Local, cx)
            })
            .unwrap();
        visual.update(|window, cx| window.draw(cx).clear());
    }
}
