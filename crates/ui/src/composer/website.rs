use super::*;
use std::sync::Arc;
use zuse_engine::website::{Request, Saved, Secret, watch_requests};
use zuse_viewport::input::TextInput;

#[cfg(feature = "appshots-fixture")]
thread_local! {
    static TARGETS: std::cell::RefCell<HashMap<String, Point<Pixels>>> = Default::default();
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
    });
    element.into_any_element()
}

pub(super) struct Panel {
    request: Arc<Request>,
    state: Entity<AppState>,
    inputs: Vec<Entity<TextInput>>,
    password: Entity<TextInput>,
    saved: Option<Saved>,
    available: bool,
    remember: bool,
    unlocking: bool,
    review: bool,
    submitted: bool,
    error: Option<&'static str>,
    focus: FocusHandle,
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.request.decline();
    }
}

fn visible(state: &AppState, request: &Request) -> bool {
    let Some(engine) = state.engine().filter(|engine| engine.on_this_machine()) else {
        return false;
    };
    !state.workspace_content_revoked
        && !state.workspace_switch_requested
        && state.connection == crate::state::ConnectionStatus::Ready
        && state.selected_chat_row().is_some_and(|chat| {
            !chat.archived
                && state.local_device_id.as_deref() == Some(chat.device_id.as_str())
                && engine
                    .profile_id()
                    .is_some_and(|profile| request.matches(profile, &chat.id))
        })
}

impl Composer {
    pub(crate) fn cancel_website(&mut self, cx: &mut Context<Self>) {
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
        let request = watch_requests()
            .borrow()
            .iter()
            .find(|request| visible(self.state.read(cx), request))
            .cloned();
        if self
            .website
            .as_ref()
            .is_some_and(|panel| Some(panel.read(cx).request.id) != request.as_ref().map(|r| r.id))
        {
            self.cancel_website(cx);
        }
        let request = request?;
        if self.website.is_none() {
            self.input.update(cx, |input, _| input.cancel_dictation());
            self.website = Some(cx.new(|cx| Panel::new(request, self.state.clone(), window, cx)));
        }
        self.website.clone()
    }
}

impl Panel {
    fn new(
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
        let available = request.has_saved();
        window.focus(&inputs[0].focus_handle(cx), cx);
        Self {
            request,
            state,
            inputs,
            password,
            saved: None,
            available,
            remember: false,
            unlocking: false,
            review: false,
            submitted: false,
            error: None,
            focus: cx.focus_handle(),
        }
    }

    fn unlock(&mut self, cx: &mut Context<Self>) {
        if self.unlocking || self.submitted || !visible(self.state.read(cx), &self.request) {
            return;
        }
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
        if event.is_keyboard()
            || event.click_count() != 1
            || self.review != review
            || self.unlocking
            || self.submitted
            || !visible(self.state.read(cx), &self.request)
        {
            return;
        }
        let values: Vec<_> = self
            .inputs
            .iter()
            .map(|input| Secret::new(input.read(cx).value(cx)))
            .collect();
        let save = self
            .remember
            .then(|| Secret::new(self.password.read(cx).value(cx)));
        self.error = None;
        if self
            .request
            .fields()
            .iter()
            .zip(&values)
            .any(|(field, value)| {
                !(field.reusable && self.saved.is_some()) && !(1..=4096).contains(&value.len())
            })
        {
            self.error = Some("Fill every field before continuing.");
        } else if save
            .as_ref()
            .is_some_and(|p| !(12..=1024).contains(&p.len()))
        {
            self.error = Some("Choose a local passphrase of at least 12 characters.");
        } else if self.request.order().is_some() && !review {
            self.review = true;
            window.focus(&self.focus, cx);
        } else if self.request.submit(values, self.saved.take(), save) {
            self.submitted = true;
            self.inputs.clear();
            self.password
                .update(cx, |input, cx| input.set_value(String::new(), cx));
            window.focus(&self.focus, cx);
        } else {
            self.request.decline();
        }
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
        let review = self.review;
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
                    .child(if review {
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
                    .min_w_0()
                    .max_w_full()
                    .text_color(theme.text_strong)
                    .child(site.url.as_str().to_owned()),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(theme.text_muted)
                    .child(format!("{} asks · {}", site.name, site.purpose)),
            );
        if self.submitted {
            body = body.child("Waiting for the website…");
        } else if review {
            let order = self.request.order().unwrap();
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
            let reusable = self.request.fields().iter().any(|field| field.reusable);
            if reusable && !self.available {
                body = body.child(target(
                    "website-save",
                    crate::popover::btn_ghost(
                        &theme,
                        if self.remember {
                            "Use once instead"
                        } else {
                            "Remember reusable fields…"
                        },
                        "website-save",
                    )
                    .id("website-save")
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
                        "New passphrase · at least 12 characters"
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
                        "website-unlock",
                        dither_key(
                            "website-unlock",
                            if self.unlocking {
                                "Unlocking…"
                            } else {
                                "Use saved"
                            },
                            self.unlocking,
                            &theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.unlock(cx))),
                    ));
                }
                body = body.child(
                    tools.child(target(
                        "website-forget",
                        crate::popover::btn_ghost(&theme, "Forget", "website-forget")
                            .id("website-forget")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.unlocking || !visible(this.state.read(cx), &this.request) {
                                    return;
                                }
                                if this.request.forget() {
                                    this.saved = None;
                                    this.available = false;
                                    this.error = None;
                                    this.password
                                        .update(cx, |input, cx| input.set_value(String::new(), cx));
                                } else {
                                    this.error = Some("Couldn’t forget this item.");
                                }
                                cx.notify();
                            })),
                    )),
                );
            }
            for (index, (field, input)) in
                self.request.fields().iter().zip(&self.inputs).enumerate()
            {
                let label = if !field.reusable {
                    format!("{} ({}) · once", field.label, field.name)
                } else if self.remember {
                    format!("{} · save", field.label)
                } else {
                    field.label.clone()
                };
                body = if field.reusable && self.saved.is_some() {
                    body.child(
                        div()
                            .debug_selector(move || format!("website-saved-{index}"))
                            .child(format!("{label} · saved")),
                    )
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
                    .on_click(cx.listener(|this, _, _, _| this.request.decline())),
            ));
        if review {
            footer = footer.child(target(
                "website-back",
                crate::popover::btn_ghost(&theme, "Back", "website-back")
                    .id("website-back")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.review = false;
                        cx.notify();
                    })),
            ));
        }
        let (key, label) = if review {
            ("website-confirm", "CONFIRM")
        } else if self.request.order().is_some() {
            ("website-review", "Review purchase")
        } else if self.remember {
            ("website-send", "Save and send")
        } else {
            ("website-send", "Send once")
        };
        footer = footer.child(target(
            key,
            dither_key(key, label, self.unlocking, &theme).on_click(
                cx.listener(move |this, event, window, cx| this.advance(event, review, window, cx)),
            ),
        ));
        let panel = div()
            .track_focus(&self.focus)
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
            .child(body)
            .when(review && !self.submitted, |el| {
                let order = self.request.order().unwrap();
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
                el.child(div().px(px(14.)).pb(px(8.)).child(message))
            })
            .when(!self.submitted, |el| el.child(footer));
        crate::frost::floating_glass(COMPOSER_RADIUS, 20., panel)
    }
}
