//! Where the account's cloud computers run: Zuse Cloud, or a cloud account
//! the owner connected with their own key. One select on the Machine page
//! picks it; one dialog connects, re-keys and removes accounts.
use super::*;
use crate::assets::cloud_mark;
use crate::cloud_settings::kit;
use crate::connect_dialog::{self as dialog, Kind, Over, Tone};

const MENU: &str = "cloud-machine-runs-on";
const MENU_WIDTH: f32 = 260.;
const OFFER_HEIGHT: f32 = 36.;
/// The last row is cut in half, which says that the list scrolls.
const OFFERS_SHOWN: f32 = 7.5;

#[derive(Clone, Debug)]
struct Connection {
    id: String,
    provider: String,
    label: String,
    status: String,
    failure: Option<String>,
    /// Saved non-secret settings, resent when the key is replaced.
    values: BTreeMap<String, String>,
}

#[derive(Clone, Debug)]
struct Field {
    name: String,
    label: String,
    secret: bool,
    required: bool,
}

#[derive(Clone, Debug)]
struct Offer {
    id: String,
    label: String,
    /// Where the provider hands out keys.
    keys_url: Option<String>,
    fields: Vec<Field>,
}

/// The key form for one provider.
struct Form {
    provider: String,
    /// The connection being keyed: an existing one, or the one this form
    /// just created and is waiting on.
    connection: Option<String>,
    /// Opened to replace an existing connection's key.
    replacing: bool,
    name: Entity<TextInput>,
    fields: Vec<(Field, Entity<TextInput>)>,
    more: bool,
    /// Its key was sent, so the dialog closes once that key works.
    submitted: bool,
    _submit: Vec<Subscription>,
}

enum Step {
    /// Connected accounts, then the providers that can be added.
    Browse,
    Key(Form),
}

pub(super) struct CloudsView {
    /// The service offers connections (it answered the list).
    available: bool,
    connections: Vec<Connection>,
    offers: Vec<Offer>,
    /// `None` is Zuse Cloud.
    active: Option<String>,
    step: Option<Step>,
    /// The connection whose removal is being confirmed.
    removing: Option<String>,
    error: Option<String>,
    focus: FocusHandle,
    poll: Option<Task<()>>,
    polls: u32,
}

impl CloudsView {
    pub(super) fn new(cx: &mut Context<RepositoryPanel>) -> Self {
        Self {
            available: false,
            connections: vec![],
            offers: vec![],
            active: None,
            step: None,
            removing: None,
            error: None,
            focus: cx.focus_handle(),
            poll: None,
            polls: 0,
        }
    }
    fn find(&self, id: &str) -> Option<&Connection> {
        self.connections.iter().find(|c| c.id == id)
    }
    /// A provider's name, as its driver states it.
    fn provider_name<'a>(&'a self, id: &'a str) -> &'a str {
        let offer = self.offers.iter().find(|offer| offer.id == id);
        offer.map_or(id, |offer| &offer.label)
    }
    /// The form's connection, once it exists.
    fn keyed(&self) -> Option<&Connection> {
        match &self.step {
            Some(Step::Key(form)) => self.find(form.connection.as_deref()?),
            _ => None,
        }
    }
}

/// What went wrong, from the service's code.
fn failure_copy(code: &str) -> &'static str {
    let has = |what: &str| code.contains(what);
    if has("provider_credentials_rejected") {
        "That key wasn't accepted. Check it and try again."
    } else if has("provider_connection_in_use") {
        "Cloud computers still use this account. Delete them first."
    } else if has("provider_connection_rate_limited") {
        "That was quick. Wait a few seconds and try again."
    } else if has("provider_connection_limit") {
        "You've connected as many accounts as you can. Remove one first."
    } else if has("provider_connection_endpoint_refused") {
        "The API address must be a public https:// address."
    } else if has("provider_connection_field") || has("invalid_provider_connection") {
        "Check these settings and try again."
    } else if has("provider_rate_limited") || has("provider_unavailable") || has("provider_timeout")
    {
        "The provider didn't answer. Try again in a moment."
    } else {
        "Something went wrong. Try again."
    }
}

/// `base`, or `base 2`, `base 3`… when that name is taken.
fn free_name(base: &str, taken: &[&str]) -> String {
    std::iter::once(base.to_owned())
        .chain((2..).map(|n| format!("{base} {n}")))
        .find(|name| !taken.contains(&name.as_str()))
        .unwrap_or_default()
}

impl RepositoryPanel {
    pub(super) fn load_clouds(&mut self, cx: &mut Context<Self>) {
        if self.pending.values().any(|p| p.kind == "driver-list") {
            return;
        }
        self.call(
            "driver-list",
            methods::CLOUD_PROVIDER_CONNECTIONS,
            json!({}),
            cx,
        );
    }
    fn clouds_saving(&self) -> bool {
        self.pending
            .values()
            .any(|p| p.kind.starts_with("driver-") && p.kind != "driver-list")
    }
    pub(in crate::cloud_repositories) fn clouds_failed(
        &mut self,
        kind: &str,
        error: String,
        cx: &mut Context<Self>,
    ) {
        if kind != "driver-list" {
            self.machine.clouds.error = Some(failure_copy(&error).into());
            if let Some(Step::Key(form)) = &mut self.machine.clouds.step {
                form.submitted = false;
            }
        } else if error.contains("provider_connections_missing") {
            // This service doesn't offer connections: hide the choice.
            self.machine.clouds.available = false;
        }
        self.schedule_clouds_poll(cx);
        cx.notify();
    }
    pub(in crate::cloud_repositories) fn receive_clouds(
        &mut self,
        kind: &str,
        data: Value,
        cx: &mut Context<Self>,
    ) {
        if kind != "driver-list" {
            self.machine.clouds.error = None;
            self.machine.clouds.polls = 0;
            // A list read from before this change would answer with old state.
            self.pending.retain(|_, p| p.kind != "driver-list");
            let clouds = &mut self.machine.clouds;
            if let (Some(id), Some(Step::Key(form))) =
                (data["connectionId"].as_str(), &mut clouds.step)
                // The dialog may have moved on to another provider meanwhile.
                && form.submitted
                && data["provider"].as_str().is_none_or(|p| p == form.provider)
            {
                form.connection.get_or_insert_with(|| id.to_owned());
                if let Some(row) = clouds.connections.iter_mut().find(|c| c.id == id) {
                    row.status = "verifying".into();
                }
            }
            self.load_clouds(cx);
            cx.notify();
            return;
        }
        let saving = self.clouds_saving();
        let clouds = &mut self.machine.clouds;
        clouds.available = true;
        let text = |value: &Value| value.as_str().map(str::to_owned);
        clouds.connections = data["connections"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| {
                Some(Connection {
                    id: text(&row["connectionId"])?,
                    provider: text(&row["provider"])?,
                    label: text(&row["label"])?,
                    status: text(&row["status"]).unwrap_or_default(),
                    failure: text(&row["failureCode"]),
                    values: serde_json::from_value(row["fields"].clone()).unwrap_or_default(),
                })
            })
            .collect();
        clouds.offers = data["providers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| {
                Some(Offer {
                    id: text(&row["id"])?,
                    label: text(&row["label"])?,
                    keys_url: text(&row["keysUrl"]).filter(|url| url.starts_with("https://")),
                    fields: row["fields"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|field| {
                            Some(Field {
                                name: text(&field["name"])?,
                                label: text(&field["label"])?,
                                secret: field["secret"] == true,
                                required: field["required"] == true,
                            })
                        })
                        .collect(),
                })
            })
            .collect();
        clouds
            .offers
            .sort_by_key(|offer| offer.label.to_lowercase());
        // The key this dialog was waiting on works: use it, and close.
        let accepted = clouds
            .keyed()
            .filter(|c| c.status == "ready")
            .map(|c| c.id.clone());
        if let (Some(id), Some(Step::Key(form))) = (accepted, &clouds.step)
            && form.submitted
            && !saving
        {
            if !form.replacing {
                clouds.active = Some(id);
            }
            clouds.step = None;
        }
        if clouds
            .active
            .as_deref()
            .is_some_and(|id| clouds.find(id).is_none())
        {
            clouds.active = None;
        }
        self.schedule_clouds_poll(cx);
        cx.notify();
    }
    /// Reads again while a key is being checked.
    fn schedule_clouds_poll(&mut self, cx: &mut Context<Self>) {
        let clouds = &mut self.machine.clouds;
        if !clouds.connections.iter().any(|c| c.status == "verifying") {
            clouds.poll = None;
            clouds.polls = 0;
            return;
        }
        let delay = fallback_delay(std::time::Duration::from_secs(2), clouds.polls);
        clouds.polls = clouds.polls.saturating_add(1);
        clouds.poll = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                this.machine.clouds.poll = None;
                this.load_clouds(cx);
            });
        }));
    }

    fn browse_clouds(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overflow = None;
        let clouds = &mut self.machine.clouds;
        clouds.step = Some(Step::Browse);
        clouds.removing = None;
        clouds.error = None;
        window.focus(&clouds.focus, cx);
        cx.notify();
    }
    fn close_clouds(&mut self, cx: &mut Context<Self>) {
        let clouds = &mut self.machine.clouds;
        clouds.step = None;
        clouds.removing = None;
        clouds.error = None;
        cx.notify();
    }
    /// Opens the key form to add `provider`, or to replace the key of the
    /// connection `replace`.
    fn open_cloud_form(
        &mut self,
        provider: String,
        replace: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let clouds = &self.machine.clouds;
        let existing = replace.as_deref().and_then(|id| clouds.find(id)).cloned();
        let taken: Vec<&str> = clouds
            .connections
            .iter()
            .map(|c| c.label.as_str())
            .collect();
        let label = existing
            .as_ref()
            .map(|c| c.label.clone())
            .unwrap_or_else(|| free_name(clouds.provider_name(&provider), &taken));
        let specs = clouds
            .offers
            .iter()
            .find(|offer| offer.id == provider)
            .map(|offer| offer.fields.clone())
            .unwrap_or_default();
        let name = cx.new(|cx| {
            let mut input = TextInput::new("Name", window, cx);
            input.set_value(label, cx);
            input
        });
        let mut fields: Vec<(Field, Entity<TextInput>)> = specs
            .into_iter()
            .map(|field| {
                let value = existing
                    .as_ref()
                    .and_then(|c| c.values.get(&field.name).cloned());
                let input = cx.new(|cx| {
                    let mut input = if field.secret {
                        TextInput::password("Paste your key", window, cx)
                    } else {
                        TextInput::new(
                            if field.required {
                                "Required"
                            } else {
                                "Default"
                            },
                            window,
                            cx,
                        )
                    };
                    if let Some(value) = value {
                        input.set_value(value, cx);
                    }
                    input
                });
                (field, input)
            })
            .collect();
        // The key first, whatever order the service lists them in.
        fields.sort_by_key(|(field, _)| (!field.secret, !field.required));
        let mut submit = vec![];
        for input in fields.iter().map(|(_, input)| input).chain([&name]) {
            cx.observe(input, |_, _, cx| cx.notify()).detach();
            submit.push(
                cx.subscribe(input, |this, _, _: &crate::input::Submitted, cx| {
                    this.submit_cloud(cx)
                }),
            );
        }
        if let Some((_, first)) = fields.first() {
            window.focus(&first.focus_handle(cx), cx);
        }
        let clouds = &mut self.machine.clouds;
        clouds.error = None;
        clouds.removing = None;
        clouds.step = Some(Step::Key(Form {
            provider,
            connection: existing.map(|c| c.id),
            replacing: replace.is_some(),
            name,
            fields,
            more: false,
            submitted: false,
            _submit: submit,
        }));
        cx.notify();
    }
    /// Whether the open form's key is on its way or being checked.
    fn cloud_checking(&self) -> bool {
        self.clouds_saving()
            || self
                .machine
                .clouds
                .keyed()
                .is_some_and(|c| c.status == "verifying")
            // Created, but not in a list read yet.
            || matches!(&self.machine.clouds.step, Some(Step::Key(form))
                if form.connection.is_some() && self.machine.clouds.keyed().is_none())
    }
    fn cloud_form_ready(&self, cx: &App) -> bool {
        let Some(Step::Key(form)) = &self.machine.clouds.step else {
            return false;
        };
        !self.cloud_checking()
            && !form.name.read(cx).value(cx).trim().is_empty()
            && !form.fields.is_empty()
            && form.fields.iter().all(|(field, input)| {
                !field.required || !input.read(cx).value(cx).trim().is_empty()
            })
    }
    fn submit_cloud(&mut self, cx: &mut Context<Self>) {
        if !self.cloud_form_ready(cx) {
            return;
        }
        let Some(Step::Key(form)) = &self.machine.clouds.step else {
            return;
        };
        let fields: BTreeMap<String, String> = form
            .fields
            .iter()
            .map(|(field, input)| {
                (
                    field.name.clone(),
                    input.read(cx).value(cx).trim().to_owned(),
                )
            })
            .filter(|(_, value)| !value.is_empty())
            .collect();
        let label = form.name.read(cx).value(cx).trim().to_owned();
        let (kind, method, params) = match &form.connection {
            // Also a second try at a new connection whose key was refused.
            Some(id) => (
                "driver-rotate",
                methods::CLOUD_PROVIDER_CONNECTION_ROTATE,
                json!({"connectionId":id,"label":label,"fields":fields}),
            ),
            None => (
                "driver-create",
                methods::CLOUD_PROVIDER_CONNECTION_CREATE,
                json!({"provider":form.provider,"label":label,"fields":fields}),
            ),
        };
        self.machine.clouds.error = None;
        if let Some(Step::Key(form)) = &mut self.machine.clouds.step {
            form.submitted = true;
        }
        self.call(kind, method, params, cx);
        cx.notify();
    }
    fn remove_cloud(&mut self, id: String, cx: &mut Context<Self>) {
        if self.clouds_saving() {
            return;
        }
        self.machine.clouds.removing = None;
        self.machine.clouds.error = None;
        self.call(
            "driver-delete",
            methods::CLOUD_PROVIDER_CONNECTION_DELETE,
            json!({"connectionId":id}),
            cx,
        );
        cx.notify();
    }

    /// "Runs on": the select, or nothing when the service has no choice.
    pub(super) fn runs_on_row(&self, cx: &mut Context<Self>) -> Option<Div> {
        let clouds = &self.machine.clouds;
        if !clouds.available {
            return None;
        }
        let open = self.overflow.as_deref() == Some(MENU);
        let current = clouds.active.as_deref().and_then(|id| clouds.find(id));
        let trigger = kit::select_trigger(
            MENU,
            current.map_or("Zuse Cloud".to_owned(), |c| c.label.clone()),
            open,
        )
        .w(px(180.))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.overflow = (!open).then(|| MENU.into());
            cx.notify();
        }));
        let picker = div().relative().flex_none().child(trigger).when(open, |v| {
            v.child(
                div()
                    .absolute()
                    .right(px(0.))
                    .top(relative(1.))
                    .child(deferred(
                        anchored()
                            .anchor(Anchor::TopRight)
                            .offset(point(px(0.), px(4.)))
                            .snap_to_window_with_margin(px(8.))
                            .child(self.runs_on_menu(cx)),
                    )),
            )
        });
        Some(kit::row_item(
            true,
            None,
            "Runs on",
            "Zuse Cloud, or a cloud account of your own.",
            Some(picker.into_any_element()),
        ))
    }
    fn runs_on_menu(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let clouds = &self.machine.clouds;
        let mut menu = kit::menu_surface()
            .id("cloud-machine-runs-on-menu")
            .role(Role::Menu)
            .w(px(MENU_WIDTH))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                // This click only closes the menu. Let through, one on the
                // select itself would open it again.
                cx.stop_propagation();
                this.overflow = None;
                cx.notify();
            }))
            .child(
                kit::marked_option(
                    "cloud-runs-on-zuse",
                    Some(icon("zuse-logo")),
                    "Zuse Cloud",
                    "Included with your plan",
                    clouds.active.is_none(),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.machine.clouds.active = None;
                    this.overflow = None;
                    cx.notify();
                })),
            );
        for connection in &clouds.connections {
            let id = connection.id.clone();
            let provider = connection.provider.clone();
            let status = connection.status.clone();
            let detail = match status.as_str() {
                "ready" if connection.label == clouds.provider_name(&provider) => {
                    "Your account".to_owned()
                }
                "ready" => clouds.provider_name(&provider).to_owned(),
                "verifying" => "Checking key…".to_owned(),
                _ => "Key needs replacing".to_owned(),
            };
            menu = menu.child(
                kit::marked_option(
                    SharedString::from(format!("cloud-runs-on-{id}")),
                    Some(cloud_mark(&provider)),
                    connection.label.clone(),
                    detail,
                    clouds.active.as_deref() == Some(id.as_str()),
                )
                .when(status == "verifying", |v| v.opacity(0.6))
                .on_click(cx.listener(move |this, _, window, cx| {
                    match status.as_str() {
                        "ready" => this.machine.clouds.active = Some(id.clone()),
                        "verifying" => return,
                        // A broken key can't be used: go straight to fixing it.
                        _ if this.can_manage() => {
                            this.open_cloud_form(provider.clone(), Some(id.clone()), window, cx)
                        }
                        _ => return,
                    }
                    this.overflow = None;
                    cx.notify();
                })),
            );
        }
        if self.can_manage() {
            let (glyph, label) = if clouds.connections.is_empty() {
                ("plus", "Connect your own cloud…")
            } else {
                ("settings-minimalistic", "Manage clouds…")
            };
            menu = menu.child(kit::menu_separator()).child(
                kit::menu_item("cloud-runs-on-manage", glyph, label, false)
                    .on_click(cx.listener(|this, _, window, cx| this.browse_clouds(window, cx))),
            );
        }
        menu
    }

    pub(super) fn clouds_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let card = match self.machine.clouds.step.as_ref()? {
            Step::Browse => self.browse_card(cx),
            Step::Key(form) => self.key_card(form, cx),
        };
        Some(dialog::modal(
            "cloud-connect-scrim",
            self.viewport,
            Over::Window,
            card.track_focus(&self.machine.clouds.focus)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        this.close_clouds(cx);
                        cx.stop_propagation();
                    }
                })),
        ))
    }
    fn clouds_close(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        dialog::close("cloud-connect-close")
            .on_click(cx.listener(|this, _, _, cx| this.close_clouds(cx)))
    }

    /// Connected accounts, then every provider that can be added.
    fn browse_card(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let clouds = &self.machine.clouds;
        let connected = !clouds.connections.is_empty();
        let title = if connected {
            "Your clouds"
        } else {
            "Connect your own cloud"
        };
        let busy = self.clouds_saving();
        let mut body = dialog::body().pb(px(12.));
        if let Some(error) = &clouds.error {
            body = body.child(dialog::notice(Tone::Error, error.clone(), None));
        }
        if connected {
            let mut rows = column();
            for connection in &clouds.connections {
                rows = rows.child(self.connected_cloud(connection, busy, cx));
            }
            body = body.child(rows);
        }
        let mut offers = column()
            .id("cloud-offers")
            .mx(px(-8.))
            .max_h(px(OFFER_HEIGHT * OFFERS_SHOWN))
            .overflow_y_scroll();
        for offer in &clouds.offers {
            let id = offer.id.clone();
            let name = offer.label.clone();
            offers = offers.child(
                row()
                    .id(SharedString::from(format!("cloud-offer-{id}")))
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("Connect {name}")))
                    .tab_index(0)
                    .h(px(OFFER_HEIGHT))
                    .flex_none()
                    .px(px(8.))
                    .gap(px(10.))
                    .items_center()
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(|v| v.bg(s::frame_bg()))
                    .child(cloud_mark(&id).text_color(palette::rgb(TEXT)))
                    .child(div().flex_1().min_w_0().child(s::title_text(name)))
                    .child(
                        icon("alt-arrow-right")
                            .size(px(12.))
                            .text_color(palette::rgb(MUTED)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_cloud_form(id.clone(), None, window, cx)
                    })),
            );
        }
        body = body.child(
            column()
                .gap(px(4.))
                .when(connected, |v| v.child(s::description_text("Add another")))
                .child(offers),
        );
        dialog::card("cloud-connect-dialog", title)
            .child(dialog::header(
                None,
                title,
                if connected {
                    ""
                } else {
                    "Run cloud computers on an account you already have."
                },
                Some(self.clouds_close(cx)),
            ))
            .child(body)
    }
    fn connected_cloud(&self, connection: &Connection, busy: bool, cx: &mut Context<Self>) -> Div {
        let provider = self.machine.clouds.provider_name(&connection.provider);
        let confirming = self.machine.clouds.removing.as_deref() == Some(connection.id.as_str());
        let detail = if confirming {
            "Zuse forgets its key.".to_owned()
        } else {
            match connection.status.as_str() {
                "ready" if connection.label == provider => "Connected".to_owned(),
                "ready" => provider.to_owned(),
                "verifying" => "Checking key…".to_owned(),
                _ => failure_copy(connection.failure.as_deref().unwrap_or_default()).to_owned(),
            }
        };
        let failed = !confirming && connection.status == "failed";
        let id = connection.id.clone();
        let mut actions = row().flex_none().items_center().gap(px(4.));
        if confirming {
            actions = actions
                .child(
                    dialog::button("cloud-remove-cancel", "Cancel", Kind::Quiet, true).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.machine.clouds.removing = None;
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    dialog::button("cloud-remove-confirm", "Remove", Kind::Secondary, !busy)
                        .text_color(s::destructive_text())
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.remove_cloud(id.clone(), cx)),
                        ),
                );
        } else {
            let provider = connection.provider.clone();
            let replace = id.clone();
            actions = actions
                .child(
                    dialog::button(
                        SharedString::from(format!("cloud-rekey-{id}")),
                        "Replace key",
                        Kind::Quiet,
                        !busy,
                    )
                    .when(!busy, |v| {
                        v.on_click(cx.listener(move |this, _, window, cx| {
                            this.open_cloud_form(
                                provider.clone(),
                                Some(replace.clone()),
                                window,
                                cx,
                            )
                        }))
                    }),
                )
                .child(
                    kit::icon_button(
                        SharedString::from(format!("cloud-remove-{id}")),
                        "trash-bin-minimalistic",
                        format!("Remove {}", connection.label),
                        busy,
                    )
                    .when(!busy, |v| {
                        v.on_click(cx.listener(move |this, _, _, cx| {
                            this.machine.clouds.removing = Some(id.clone());
                            this.machine.clouds.error = None;
                            cx.notify();
                        }))
                    }),
                );
        }
        row()
            .min_h(px(44.))
            .items_center()
            .gap(px(10.))
            .child(cloud_mark(&connection.provider).text_color(palette::rgb(TEXT)))
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.))
                    .child(s::title_text(if confirming {
                        format!("Remove {}?", connection.label)
                    } else {
                        connection.label.clone()
                    }))
                    .child(
                        s::description_text(detail)
                            .when(failed, |v| v.text_color(s::destructive_text())),
                    ),
            )
            .child(actions)
    }

    /// One provider's key, and its other settings behind "More options".
    fn key_card(&self, form: &Form, cx: &mut Context<Self>) -> Stateful<Div> {
        let clouds = &self.machine.clouds;
        let name = clouds.provider_name(&form.provider).to_owned();
        let keys_url = clouds
            .offers
            .iter()
            .find(|offer| offer.id == form.provider)
            .and_then(|offer| offer.keys_url.clone());
        let checking = self.cloud_checking();
        let labelled = |label: String, input: &Entity<TextInput>| {
            column()
                .gap(px(6.))
                .child(s::title_text(label))
                .child(dialog::field(input.clone()))
        };
        let mut body = dialog::body();
        for (field, input) in form.fields.iter().filter(|(f, _)| f.required) {
            let mut group = labelled(field.label.clone(), input);
            if let Some(url) = keys_url.clone().filter(|_| field.secret) {
                group = group.child(
                    row().child(
                        dialog::link("cloud-connect-get-key", format!("Get one from {name}"))
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    ),
                );
            }
            body = body.child(group);
        }
        if form.more {
            for (field, input) in form.fields.iter().filter(|(f, _)| !f.required) {
                body = body.child(labelled(field.label.clone(), input));
            }
            body = body.child(labelled("Name".into(), &form.name));
        }
        let failure = clouds.error.clone().or_else(|| {
            clouds
                .keyed()
                .filter(|c| c.status == "failed")
                .map(|c| failure_copy(c.failure.as_deref().unwrap_or_default()).into())
        });
        if checking {
            body = body.child(dialog::waiting(
                "cloud-connect-checking",
                format!("Checking your key with {name}…"),
            ));
        } else if let Some(failure) = failure {
            body = body.child(dialog::notice(Tone::Error, failure, None));
        }
        let more = (!form.more).then(|| {
            dialog::link("cloud-connect-more", "More options")
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(Step::Key(form)) = &mut this.machine.clouds.step {
                        form.more = true;
                    }
                    cx.notify();
                }))
                .into_any_element()
        });
        let enabled = self.cloud_form_ready(cx);
        let title = if form.replacing {
            let label = form
                .connection
                .as_deref()
                .and_then(|id| clouds.find(id))
                .map_or(name.clone(), |c| c.label.clone());
            format!("Replace key for {label}")
        } else {
            format!("Connect {name}")
        };
        dialog::card("cloud-connect-dialog", title.clone())
            .child(dialog::header(
                Some(
                    dialog::mark_tile(
                        cloud_mark(&form.provider)
                            .size(px(18.))
                            .text_color(palette::rgb(TEXT)),
                    )
                    .into_any_element(),
                ),
                title,
                "Your key is encrypted and never shown again.",
                Some(self.clouds_close(cx)),
            ))
            .child(body)
            .child(dialog::footer(
                more,
                vec![
                    dialog::button("cloud-connect-back", "Back", Kind::Quiet, true)
                        .on_click(cx.listener(|this, _, window, cx| this.browse_clouds(window, cx)))
                        .into_any_element(),
                    dialog::button(
                        "cloud-connect-submit",
                        if form.replacing {
                            "Save key"
                        } else {
                            "Connect"
                        },
                        Kind::Primary,
                        enabled,
                    )
                    .when(enabled, |v| {
                        v.on_click(cx.listener(|this, _, _, cx| this.submit_cloud(cx)))
                    })
                    .into_any_element(),
                ],
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::{failure_copy, free_name};

    #[test]
    fn a_second_account_gets_its_own_name() {
        assert_eq!(free_name("E2B", &[]), "E2B");
        assert_eq!(free_name("E2B", &["E2B", "E2B 2"]), "E2B 3");
    }
    #[test]
    fn failures_read_as_words() {
        assert!(failure_copy("Unavailable: provider_connection_in_use").contains("Delete them"));
        assert!(failure_copy("provider_credentials_rejected").contains("wasn't accepted"));
        assert!(!failure_copy("provider_new_code").contains('_'));
    }
}
