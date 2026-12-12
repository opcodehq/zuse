use super::*;
use std::sync::Arc;
use zuse_engine::website::{
    Item, Request, Saved, Secret, Submission, Vault, local_vault, watch_requests,
};
use zuse_viewport::input::TextInput;

#[cfg(feature = "appshots-fixture")]
thread_local! {
    static TARGETS: std::cell::RefCell<HashMap<String, Point<Pixels>>> = Default::default();
    static PAINTED: tokio::sync::watch::Sender<()> = tokio::sync::watch::channel(()).0;
}

#[cfg(feature = "appshots-fixture")]
pub async fn website_ready(name: &str) {
    let mut painted = PAINTED.with(|sender| sender.subscribe());
    drop(
        painted
            .wait_for(|_| website_target(name).is_some())
            .await
            .unwrap(),
    );
}

#[cfg(feature = "appshots-fixture")]
pub fn website_target(name: &str) -> Option<Point<Pixels>> {
    TARGETS.with(|targets| targets.borrow().get(name).copied())
}

fn target(id: impl Into<String>, element: impl IntoElement) -> gpui::AnyElement {
    let id = id.into();
    let element = div()
        .flex_none()
        .debug_selector(|| id.clone())
        .child(element);
    #[cfg(feature = "appshots-fixture")]
    let element = element.on_children_prepainted(move |bounds, _, _| {
        TARGETS.with(|targets| targets.borrow_mut().insert(id.clone(), bounds[0].center()));
        PAINTED.with(|sender| sender.send_replace(()));
    });
    element.into_any_element()
}

pub(super) struct Panel {
    composer: gpui::WeakEntity<Composer>,
    request: Arc<Request>,
    state: Entity<AppState>,
    inputs: Vec<Entity<TextInput>>,
    password: Entity<TextInput>,
    saved: Option<Saved>,
    available: bool,
    remember: bool,
    unlocking: bool,
    confirm_forget: bool,
    forgetting: bool,
    review: Option<Submission>,
    submitted: bool,
    error: Option<&'static str>,
    focus: FocusHandle,
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.request.decline();
    }
}

fn owner(state: &AppState) -> Option<Option<&str>> {
    let status = state.cloud_account.as_ref()?;
    if !status["login"].is_null() {
        return None;
    }
    match status.get("user")? {
        serde_json::Value::Null => Some(None),
        user => Some(Some(user["id"].as_str().filter(|id| !id.is_empty())?)),
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Scope {
    profile: String,
    chat: String,
    owner: Option<String>,
    device: String,
    zapper: String,
    current: bool,
}

impl Scope {
    fn selected(state: &AppState) -> Option<Self> {
        let chat = state.selected_chat_row()?;
        let zapper = state.coordinator_for_chat(&chat.id)?;
        if state.workspace_content_revoked
            || state.workspace_switch_requested
            || state.connection != crate::state::ConnectionStatus::Ready
            || !state.engine()?.on_this_machine()
            || chat.archived
            || zapper.config.home_device_id != chat.device_id
            || state.local_device_id.as_deref() != Some(chat.device_id.as_str())
        {
            return None;
        }
        Some(Self {
            profile: state.engine()?.profile_id()?.to_owned(),
            chat: chat.id.clone(),
            device: chat.device_id.clone(),
            owner: owner(state)?.map(str::to_owned),
            zapper: zapper.id.clone(),
            current: zapper.coordinator_chat_id == chat.id,
        })
    }

    fn open(&self) -> Option<Vault> {
        local_vault(
            &self.profile,
            &self.device,
            self.owner.as_deref(),
            &self.zapper,
        )
    }

    fn matches(&self, request: &Request) -> bool {
        self.current
            && self.zapper == request.site.zapper_id
            && request.matches(
                &self.profile,
                &self.chat,
                self.owner.as_deref(),
                &self.device,
            )
    }

    fn pending(&self) -> Option<Arc<Request>> {
        watch_requests()
            .borrow()
            .iter()
            .find(|r| self.matches(r))
            .cloned()
    }
}

fn visible(state: &AppState, request: &Request) -> bool {
    Scope::selected(state).is_some_and(|scope| scope.matches(request))
}

impl Composer {
    pub(crate) fn leave_website_chat(&mut self, cx: &mut Context<Self>) {
        if let Some(scope) = Scope::selected(self.state.read(cx)) {
            self.website_scope = Some(scope);
        }
        self.cancel_website(cx);
    }

    pub(super) fn cancel_website(&mut self, cx: &mut Context<Self>) {
        if let Some(scope) = self.website_scope.take().filter(|scope| scope.current) {
            watch_requests().borrow().decline(
                &scope.profile,
                &scope.chat,
                scope.owner.as_deref(),
                &scope.device,
                &scope.zapper,
            );
        }
        self.close_website_panel(cx);
    }

    fn close_website_panel(&mut self, cx: &mut Context<Self>) {
        self.vault = None;
        if let Some(panel) = self.website.take() {
            panel.read(cx).request.decline();
            cx.notify();
        }
    }

    pub(super) fn website_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Panel>> {
        #[cfg(feature = "appshots-fixture")]
        TARGETS.with(|targets| targets.borrow_mut().clear());
        self.website_results
            .retain(|delivery| delivery.receipt.current());
        self.website_scope = Scope::selected(self.state.read(cx));
        let request = self.website_scope.as_ref().and_then(Scope::pending);
        if self
            .website
            .as_ref()
            .is_some_and(|panel| Some(panel.read(cx).request.id) != request.as_ref().map(|r| r.id))
        {
            self.close_website_panel(cx);
        }
        let request = request?;
        if self.website.is_none() {
            self.input.update(cx, |input, _| input.cancel_dictation());
            let composer = cx.weak_entity();
            self.website =
                Some(cx.new(|cx| Panel::new(composer, request, self.state.clone(), window, cx)));
        }
        self.website.clone()
    }
}

pub(super) struct Delivery {
    receipt: zuse_engine::website::Receipt,
    status: &'static str,
    confirmed: chrono::DateTime<chrono::Local>,
    id: uuid::Uuid,
}

pub(super) struct Manager {
    id: uuid::Uuid,
    vault: Vault,
    selection: Scope,
    focus: FocusHandle,
    items: Option<Vec<Item>>,
    busy: bool,
    confirm: Option<Item>,
    failed: bool,
}

impl Manager {
    fn active(&self, state: &AppState) -> bool {
        self.vault.current() && Scope::selected(state).as_ref() == Some(&self.selection)
    }
}

fn result_message(status: &str, checkout: bool) -> (&'static str, &'static str) {
    match (status, checkout) {
        ("completed", _) => (
            "website-completed",
            "Completed. The merchant confirmed your order.",
        ),
        ("not_sent", true) => (
            "website-not-sent",
            "Not sent this time. Check any earlier payment with the merchant.",
        ),
        ("not_sent", false) => (
            "website-not-sent",
            "Not sent. The form stayed on this device.",
        ),
        ("submitted", true) => (
            "website-submitted",
            "Submitted. The order isn’t confirmed. Check with the merchant before paying again.",
        ),
        (_, true) => (
            "website-uncertain",
            "Payment uncertain. Check with the merchant before paying again.",
        ),
        ("submitted", false) => (
            "website-submitted",
            "Submitted. The website accepted your form.",
        ),
        _ => (
            "website-unconfirmed",
            "Submission unconfirmed. Check with the website before trying again.",
        ),
    }
}

fn vault_action(
    theme: &Theme,
    label: &str,
    id: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    let id = id.into();
    crate::popover::btn_ghost(theme, label, id.clone())
        .id(id)
        .role(Role::Button)
        .aria_label(SharedString::from(label.to_owned()))
        .tab_index(0)
        .focus_visible(|style| style.border_1().border_color(theme.accent))
        .capture_key_down(|event, window, cx| {
            if event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                window.prevent_default();
                cx.stop_propagation();
            }
        })
}

fn navigate(event: &KeyDownEvent, window: &mut Window, cx: &mut App) {
    let stroke = &event.keystroke;
    if stroke.key == "tab"
        && !stroke.modifiers.control
        && !stroke.modifiers.alt
        && !stroke.modifiers.platform
    {
        if stroke.modifiers.shift {
            window.focus_prev(cx);
        } else {
            window.focus_next(cx);
        }
        cx.stop_propagation();
    }
}

impl Composer {
    fn refresh_items(&mut self, forget: Option<Item>, cx: &mut Context<Self>) {
        let Some(manager) = self.vault.as_mut() else {
            return;
        };
        let id = manager.id;
        let store = manager.vault.clone();
        if manager.busy || !manager.active(self.state.read(cx)) {
            return;
        }
        manager.busy = true;
        manager.confirm = None;
        manager.failed = false;
        let selection = manager.selection.clone();
        cx.notify();
        let refresh = cx.background_executor().spawn(async move {
            if !selection.open().is_some_and(|v| store.same_scope(&v)) {
                return (None, forget.is_some());
            }
            store.manage(&selection.chat, forget.as_ref())
        });
        cx.spawn(async move |this, cx| {
            let (items, failed) = refresh.await;
            let _ = this.update(cx, |this, cx| {
                let Some(manager) = this.vault.as_mut().filter(|m| m.id == id) else {
                    return;
                };
                if manager.active(this.state.read(cx)) {
                    manager.items = items;
                    manager.failed = failed;
                    manager.busy = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn vault_button(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let selection = self.website_scope.clone()?;
        let store = selection.open()?;
        let mut results = self
            .website_results
            .iter()
            .rev()
            .filter(|d| d.receipt.matches(&store, &selection.chat));
        let result = results.next();
        if !selection.current && result.is_none() {
            return None;
        }
        let earlier = results.count();
        let theme = Theme::of(cx).clone();
        let button = selection.current.then(|| {
            vault_action(&theme, "Saved items", "website-vault")
                .track_focus(&self.vault_focus)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if !store.current()
                        || Scope::selected(this.state.read(cx)).as_ref() != Some(&selection)
                    {
                        return;
                    }
                    let focus = cx.focus_handle().tab_index(0).tab_stop(true);
                    window.focus(&focus, cx);
                    this.vault = Some(Manager {
                        id: uuid::Uuid::new_v4(),
                        vault: store.clone(),
                        selection: selection.clone(),
                        focus,
                        busy: false,
                        items: None,
                        confirm: None,
                        failed: false,
                    });
                    this.refresh_items(None, cx);
                }))
        });
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .justify_end()
                .when_some(result, |row, delivery| {
                    let (id, message) = result_message(delivery.status, delivery.receipt.checkout);
                    let confirmed = delivery.confirmed.format("%H:%M:%S");
                    let key = delivery.id;
                    row.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .text_color(theme.text_strong)
                            .whitespace_normal()
                            .child(target(id, format!("{confirmed} · {message}")))
                            .when(earlier > 0, |el| el.child(format!(" {earlier} earlier."))),
                    )
                    .child(target(
                        "website-dismiss",
                        vault_action(&theme, "Dismiss", "website-dismiss").on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.website_results.retain(|d| d.id != key);
                                cx.notify();
                            },
                        )),
                    ))
                })
                .when_some(button, |row, button| {
                    row.child(target("website-vault", button))
                }),
        )
    }

    pub(super) fn vault_panel(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let manager = self.vault.as_ref()?;
        if !manager.active(self.state.read(cx)) {
            self.vault = None;
            return None;
        }
        let instance = manager.id;
        let theme = Theme::of(cx).clone();
        let mut body = div()
            .id("website-items")
            .max_h(window.viewport_size().height * 0.45)
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(10.));
        match &manager.items {
            _ if manager.busy => body = body.child("Updating saved items…"),
            None => body = body.child("Saved items are unavailable on this device."),
            Some(items) if items.is_empty() => {
                body = body.child(target("website-empty", "No saved items for this Zapper."))
            }
            Some(items) => {
                for item in items.iter().cloned() {
                    let kind = match item.kind.as_str() {
                        "checkout" => "Card",
                        "login" => "Login",
                        _ => "Contact",
                    };
                    let confirm = manager.confirm.as_ref() == Some(&item);
                    let key =
                        SharedString::from(format!("website-forget-{}-{}", item.kind, item.origin));
                    let action = if confirm { "permanent" } else { "forget" };
                    let id = format!("website-{action}-{}", item.kind);
                    let label = if confirm {
                        "Forget permanently"
                    } else {
                        "Forget"
                    };
                    body = body.child(
                        div()
                            .flex_none()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .min_w_0()
                                    .max_w_full()
                                    .whitespace_normal()
                                    .child(format!("{kind} · {}", item.origin)),
                            )
                            .child(target(
                                id,
                                vault_action(&theme, label, key).on_click(cx.listener(
                                    move |this, event: &gpui::ClickEvent, window, cx| {
                                        if event.click_count() != 1 {
                                            return;
                                        }
                                        let Some(manager) = this
                                            .vault
                                            .as_mut()
                                            .filter(|m| m.id == instance && !m.busy)
                                        else {
                                            return;
                                        };
                                        if confirm && manager.confirm.as_ref() == Some(&item) {
                                            window.focus(&manager.focus, cx);
                                            this.refresh_items(Some(item.clone()), cx);
                                        } else {
                                            manager.confirm = Some(item.clone());
                                        }
                                        cx.notify();
                                    },
                                )),
                            )),
                    );
                }
            }
        }
        Some(
            div()
                .tab_group()
                .capture_key_down(navigate)
                .w_full()
                .flex()
                .flex_col()
                .gap(px(12.))
                .p(px(14.))
                .rounded(px(COMPOSER_RADIUS))
                .border_1()
                .border_color(theme.composer_glass_border())
                .text_color(theme.text)
                .text_size(px(13.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child("Saved items on this device"),
                        )
                        .child(target(
                            "website-close",
                            vault_action(&theme, "Done", "website-close")
                                .track_focus(&manager.focus)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.vault = None;
                                    window.focus(&this.vault_focus, cx);
                                    cx.notify();
                                })),
                        )),
                )
                .child(body)
                .when(manager.failed, |el| el.child("Couldn’t forget this item.")),
        )
    }
}

impl Panel {
    fn new(
        composer: gpui::WeakEntity<Composer>,
        request: Arc<Request>,
        state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let inputs: Vec<_> = request
            .fields()
            .iter()
            .map(|_| cx.new(|cx| TextInput::password("Enter privately", window, cx)))
            .collect();
        let password = cx.new(|cx| TextInput::password("Local passphrase", window, cx));
        let submitted = !request.waiting_for_input();
        let available = !submitted && request.has_saved();
        if !submitted {
            window.focus(&inputs[0].focus_handle(cx), cx);
        }
        Self {
            composer,
            request,
            state,
            inputs,
            password,
            saved: None,
            available,
            remember: false,
            unlocking: false,
            confirm_forget: false,
            forgetting: false,
            review: None,
            submitted,
            error: None,
            focus: cx.focus_handle(),
        }
    }

    fn forget(&mut self, event: &gpui::ClickEvent, confirm: bool, cx: &mut Context<Self>) {
        if event.click_count() != 1
            || self.unlocking
            || self.forgetting
            || self.submitted
            || !visible(self.state.read(cx), &self.request)
        {
            return;
        }
        if !confirm || !self.confirm_forget {
            self.confirm_forget = true;
            cx.notify();
            return;
        }
        self.confirm_forget = false;
        self.forgetting = true;
        let request = self.request.clone();
        let forgotten = cx
            .background_executor()
            .spawn(async move { request.forget() });
        cx.spawn(async move |this, cx| {
            let removed = forgotten.await;
            let _ = this.update(cx, |this, cx| {
                this.forgetting = false;
                if removed {
                    this.saved = None;
                    this.available = false;
                    this.error = None;
                    this.password
                        .update(cx, |input, cx| input.set_value(String::new(), cx));
                } else {
                    this.error = Some("Couldn’t forget this item.");
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn unlock(&mut self, cx: &mut Context<Self>) {
        if self.unlocking
            || self.forgetting
            || self.submitted
            || !visible(self.state.read(cx), &self.request)
        {
            return;
        }
        self.confirm_forget = false;
        self.unlocking = true;
        let request = self.request.clone();
        let passphrase = Secret::new(self.password.read(cx).value(cx));
        self.password
            .update(cx, |input, cx| input.set_value(String::new(), cx));
        let unlocked = cx
            .background_executor()
            .spawn(async move { request.unlock(passphrase) });
        cx.spawn(async move |this, cx| {
            let saved = unlocked.await;
            let _ = this.update(cx, |this, cx| {
                this.unlocking = false;
                this.error = saved
                    .is_none()
                    .then_some("Couldn’t unlock this item. Check your passphrase.");
                this.saved = saved;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn advance(
        &mut self,
        event: &gpui::ClickEvent,
        review: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if (review && event.is_keyboard())
            || event.click_count() != 1
            || self.review.is_some() != review
            || self.unlocking
            || self.forgetting
            || self.submitted
            || !visible(self.state.read(cx), &self.request)
        {
            return;
        }
        self.error = None;
        self.confirm_forget = false;
        let Some(entry) = self.review.take() else {
            let values = self
                .inputs
                .iter()
                .map(|input| Secret::new(input.read(cx).value(cx)))
                .collect();
            let save = self
                .remember
                .then(|| Secret::new(self.password.read(cx).value(cx)));
            match self.request.prepare(values, self.saved.as_ref(), save) {
                Err(message) => {
                    self.error = Some(message);
                    cx.notify();
                    return;
                }
                Ok(entry) => {
                    self.review = Some(entry);
                    window.focus(&self.focus, cx);
                    cx.notify();
                    return;
                }
            }
        };
        let id = self.request.id;
        let confirmed = chrono::Local::now();
        let mut receipt = self.request.submit(entry, review);
        let _ = self.composer.update(cx, |_, cx| {
            cx.spawn(async move |this, cx| {
                let status = receipt.outcome().await;
                let _ = this.update(cx, |composer, cx| {
                    if receipt.current() {
                        composer.website_results.push(Delivery {
                            receipt,
                            status,
                            confirmed,
                            id,
                        });
                        cx.notify();
                    }
                });
            })
            .detach();
        });
        self.saved = None;
        self.submitted = true;
        self.inputs.clear();
        self.password
            .update(cx, |input, cx| input.set_value(String::new(), cx));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn field(input: &Entity<TextInput>, label: String, id: String, theme: &Theme) -> gpui::Div {
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(label)
            .child(target(
                id.clone(),
                div()
                    .id(SharedString::from(id))
                    .border_1()
                    .border_color(theme.composer_glass_border())
                    .rounded(px(7.))
                    .px(px(9.))
                    .py(px(7.))
                    .child(input.clone()),
            ))
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(feature = "appshots-fixture")]
        TARGETS.with(|targets| targets.borrow_mut().clear());
        let theme = Theme::of(cx).clone();
        let site = &self.request.site;
        let review = self.review.is_some();
        let mut body = div()
            .id(if review {
                "website-order"
            } else {
                "website-entry"
            })
            .max_h((window.viewport_size().height * 0.58).max(px(150.)))
            .min_w_0()
            .max_w_full()
            .whitespace_normal()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(14.))
            .child(
                div()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_strong)
                    .child(if review && self.request.order().is_none() {
                        "Review website submission"
                    } else if review {
                        "Review purchase"
                    } else if self.request.order().is_some() {
                        "Private checkout"
                    } else if site.kind == "login" {
                        "Private login"
                    } else {
                        "Private website form"
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(theme.text_muted)
                    .child(format!("{} asks · {}", site.name, site.purpose)),
            );
        if self.submitted {
            body = body.child(target("website-waiting", "Waiting for the website…"));
        } else if review {
            if !self.request.merchant_text().is_empty() {
                body = body.child(target(
                    "website-merchant-text",
                    div()
                        .flex_none()
                        .child("Text from the website")
                        .child(div().child(self.request.merchant_text().to_owned())),
                ));
            }
            if let Some(order) = self.request.order() {
                body = body
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme.text_strong)
                            .child(order.merchant.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .child(format!("Order {} · {}", order.id, order.description)),
                    )
                    .child(if self.remember {
                        "Confirm to pay and save the marked fields locally."
                    } else {
                        "Confirm to pay once."
                    });
            } else {
                body = body.child(if self.remember {
                    "Confirm to save the marked fields and send this form. Decline if it authorizes a payment."
                } else {
                    "Confirm to send this form once. Decline if it authorizes a payment."
                });
            }
        } else {
            let reusable = self
                .request
                .fields()
                .iter()
                .any(|field| field.reusable.is_some());
            if reusable && !self.available {
                body = body.child(target(
                    "website-save",
                    vault_action(
                        &theme,
                        if self.remember {
                            "Use once instead"
                        } else {
                            "Remember reusable fields…"
                        },
                        "website-save",
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.remember = !this.remember;
                        this.error = None;
                        this.password
                            .update(cx, |input, cx| input.set_value(String::new(), cx));
                        cx.notify();
                    })),
                ));
            }
            if self.available && self.saved.is_none() || self.remember {
                body = body.child(Self::field(
                    &self.password,
                    if self.remember {
                        "New passphrase · 12 to 1,024 characters"
                    } else {
                        "Unlock saved fields for this site"
                    }
                    .into(),
                    "website-passphrase".into(),
                    &theme,
                ));
            }
            if self.available {
                let mut tools = div().flex().flex_wrap().items_center().gap(px(6.));
                if self.saved.is_some() {
                    tools = tools.child("Using saved fields");
                } else {
                    tools = tools.child(target(
                        if self.unlocking {
                            "website-unlocking"
                        } else {
                            "website-unlock"
                        },
                        vault_action(
                            &theme,
                            if self.unlocking {
                                "Unlocking…"
                            } else {
                                "Use saved"
                            },
                            "website-unlock",
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.unlock(cx))),
                    ));
                }
                let confirm = self.confirm_forget;
                let (id, label) = if self.forgetting {
                    ("website-forgetting", "Forgetting…")
                } else if confirm {
                    ("website-permanent", "Forget permanently")
                } else {
                    ("website-forget", "Forget")
                };
                body = body.child(tools.child(target(
                    id,
                    vault_action(&theme, label, "website-forget").on_click(
                        cx.listener(move |this, event, _, cx| this.forget(event, confirm, cx)),
                    ),
                )));
            }
            for (index, (field, input)) in
                self.request.fields().iter().zip(&self.inputs).enumerate()
            {
                let mut label = field.label.clone();
                if !field.required {
                    label.push_str(" · optional");
                }
                match field.reusable {
                    None => label.push_str(" · once"),
                    Some(role) if self.remember => label.push_str(&format!(" · save as {role}")),
                    _ => {}
                }
                body = if self.saved.as_ref().is_some_and(|saved| saved.fills(index)) {
                    body.child(target(
                        format!("website-saved-{index}"),
                        div()
                            .debug_selector(move || format!("website-saved-{index}"))
                            .child(format!(
                                "{label} · saved {}",
                                field.reusable.unwrap_or_default()
                            )),
                    ))
                } else {
                    body.child(Self::field(
                        input,
                        label,
                        format!("website-field-{index}"),
                        &theme,
                    ))
                };
            }
        }
        let mut footer = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(6.))
            .px(px(12.))
            .pb(px(10.))
            .child(target(
                "website-decline",
                crate::popover::btn_ghost(&theme, "Decline", "website-decline")
                    .id("website-decline")
                    .tab_index(0)
                    .focus_visible(|style| style.bg(theme.muted_fill()))
                    .on_click(cx.listener(|this, _, _, _| this.request.decline())),
            ));
        if review {
            footer = footer.child(target(
                "website-back",
                crate::popover::btn_ghost(&theme, "Back", "website-back")
                    .id("website-back")
                    .tab_index(0)
                    .focus_visible(|style| style.bg(theme.muted_fill()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.review = None;
                        cx.notify();
                    })),
            ));
        }
        let (key, label) = if review {
            ("website-confirm", "CONFIRM")
        } else if self.request.order().is_some() {
            ("website-review", "Review purchase")
        } else {
            ("website-review", "Review form")
        };
        footer = footer.child(target(
            key,
            dither_key(key, label, self.unlocking || self.forgetting, &theme)
                .when(!review, |button| {
                    button
                        .tab_index(0)
                        .focus_visible(|style| style.border_1().border_color(theme.accent))
                })
                .on_click(cx.listener(move |this, event, window, cx| {
                    this.advance(event, review, window, cx)
                })),
        ));
        let panel = div()
            .track_focus(&self.focus)
            .tab_group()
            .capture_key_down(navigate)
            .capture_action(|_: &gpui_base::input::Copy, _, cx| cx.stop_propagation())
            .capture_action(|_: &gpui_base::input::Cut, _, cx| cx.stop_propagation())
            .w_full()
            .flex()
            .flex_col()
            .text_size(px(13.))
            .line_height(px(18.))
            .text_color(theme.text)
            .rounded(px(COMPOSER_RADIUS))
            .border_1()
            .border_color(theme.composer_glass_border())
            .child(
                div()
                    .flex_none()
                    .min_w_0()
                    .max_w_full()
                    .whitespace_normal()
                    .px(px(14.))
                    .pt(px(12.))
                    .text_color(theme.text_strong)
                    .child(self.request.destination().as_str().to_owned()),
            )
            .child(body)
            .when_some(self.request.order().filter(|_| review), |el, order| {
                el.child(
                    div()
                        .flex_none()
                        .px(px(14.))
                        .pb(px(12.))
                        .text_size(px(18.))
                        .line_height(px(24.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(format!("Total {} {}", order.currency, order.total)),
                )
            })
            .when_some(self.error, |el, message| {
                el.child(target(
                    "website-error",
                    div().px(px(14.)).pb(px(8.)).child(message),
                ))
            })
            .when(!self.submitted, |el| el.child(footer));
        crate::frost::floating_glass(COMPOSER_RADIUS, 20., panel)
    }
}
