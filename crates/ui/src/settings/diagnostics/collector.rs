//! Sending traces and metrics to the user's own collector.
use super::*;
use zuse_protocol::telemetry::{Change, Problem, Sending, Telemetry, Tested};
use zuse_viewport::input::{Changed, Submitted, TextInput};

/// Where a collector on the same computer listens.
const USUAL_ADDRESS: &str = "http://localhost:4318";

pub(crate) struct Collector {
    state: Entity<AppState>,
    /// `None` until the engine answers, and for one that can't export.
    pub(super) settings: Option<Telemetry>,
    pub(super) fields: Option<Fields>,
    /// How the last test or save went.
    pub(super) outcome: Option<Result<String, String>>,
    testing: bool,
    busy: Option<Task<()>>,
}

pub(super) struct Fields {
    address: Entity<TextInput>,
    pub(super) headers: Entity<TextInput>,
}

fn problem(problem: Problem, cx: &App) -> String {
    match problem {
        Problem::Address => tr(cx, export::problem_address),
        Problem::Protocol => tr(cx, export::problem_protocol),
        Problem::Headers => tr(cx, export::problem_headers),
        Problem::Unreachable => tr(cx, export::problem_unreachable),
        Problem::TimedOut => tr(cx, export::problem_timed_out),
        Problem::Refused { status } => tr(cx, |l| export::problem_refused(l, status.to_string())),
        Problem::Other => tr(cx, export::problem_other),
    }
}

impl Collector {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            state,
            settings: None,
            fields: None,
            outcome: None,
            testing: false,
            busy: None,
        };
        this.refresh(cx);
        this
    }

    /// Asks how sending goes. What someone is typing stays.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_none() {
            self.call(
                methods::GET_TELEMETRY_SETTINGS,
                serde_json::json!({}),
                cx,
                |this, reply, _| {
                    this.settings = reply.ok();
                },
            );
        }
    }

    fn call<T: serde::de::DeserializeOwned + 'static>(
        &mut self,
        method: &'static str,
        params: serde_json::Value,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<T, RpcError>, &mut Context<Self>) + 'static,
    ) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            self.settings = None;
            cx.notify();
            return;
        };
        self.busy = Some(cx.spawn(async move |this, cx| {
            let reply = engine.client().call_as(method, params).await;
            this.update(cx, |this, cx| {
                this.busy = None;
                done(this, reply, cx);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// The settings as typed.
    fn typed(&self, enabled: bool, cx: &App) -> Option<Change> {
        let fields = self.fields.as_ref()?;
        let headers = fields.headers.read(cx).value(cx);
        Some(Change {
            enabled,
            endpoint: fields.address.read(cx).value(cx).trim().to_owned(),
            headers: Some(headers).filter(|headers| !headers.trim().is_empty()),
        })
    }

    pub(super) fn unsaved(&self, cx: &App) -> bool {
        match (&self.settings, self.typed(false, cx)) {
            (Some(saved), Some(typed)) => {
                typed.headers.is_some()
                    || (typed.endpoint != saved.endpoint
                        && !(saved.endpoint.is_empty() && typed.endpoint == USUAL_ADDRESS))
            }
            _ => false,
        }
    }

    fn save(&mut self, change: Change, cx: &mut Context<Self>) {
        self.outcome = None;
        let params = serde_json::to_value(change).unwrap_or_default();
        self.call(
            methods::SET_TELEMETRY_SETTINGS,
            params,
            cx,
            |this, reply: Result<Telemetry, _>, cx| match reply {
                Ok(saved) => {
                    this.settings = Some(saved);
                    if let Some(fields) = &this.fields {
                        fields
                            .headers
                            .update(cx, |input, cx| input.set_value(String::new(), cx));
                    }
                }
                Err(error) => this.outcome = Some(Err(error.to_string())),
            },
        );
    }

    fn save_typed(&mut self, cx: &mut Context<Self>) {
        let enabled = self.settings.as_ref().is_some_and(|saved| saved.enabled);
        if let Some(change) = self.typed(enabled, cx) {
            self.save(change, cx);
        }
    }

    pub(super) fn switch(&mut self, cx: &mut Context<Self>) {
        let enabled = self.settings.as_ref().is_some_and(|saved| saved.enabled);
        if let Some(change) = self.typed(!enabled, cx) {
            self.save(change, cx);
        }
    }

    fn remove_headers(&mut self, cx: &mut Context<Self>) {
        if let Some(saved) = &self.settings {
            let change = Change {
                enabled: saved.enabled,
                endpoint: saved.endpoint.clone(),
                headers: Some(String::new()),
            };
            self.save(change, cx);
        }
    }

    pub(super) fn test(&mut self, cx: &mut Context<Self>) {
        let Some(change) = self.typed(true, cx).filter(|_| self.busy.is_none()) else {
            return;
        };
        self.outcome = None;
        self.testing = true;
        let params = serde_json::to_value(change).unwrap_or_default();
        self.call(
            methods::TEST_TELEMETRY,
            params,
            cx,
            |this, reply: Result<Tested, _>, cx| {
                this.testing = false;
                this.outcome = Some(match reply {
                    Ok(Tested { problem: None }) => Ok(tr(cx, export::tested)),
                    Ok(Tested {
                        problem: Some(found),
                    }) => Err(problem(found, cx)),
                    Err(error) => Err(error.to_string()),
                });
            },
        );
    }

    fn fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(saved) = self.settings.as_ref().filter(|_| self.fields.is_none()) else {
            return;
        };
        let address = if saved.endpoint.is_empty() {
            USUAL_ADDRESS.to_owned()
        } else {
            saved.endpoint.clone()
        };
        let fields = Fields {
            address: cx.new(|cx| {
                let mut input = TextInput::new(USUAL_ADDRESS, window, cx);
                input.set_value(address, cx);
                input
            }),
            headers: cx.new(|cx| TextInput::password("Authorization=Bearer …", window, cx)),
        };
        for input in [&fields.address, &fields.headers] {
            cx.subscribe(input, |this, _, _: &Submitted, cx| this.save_typed(cx))
                .detach();
            cx.subscribe(input, |this, _, _: &Changed, cx| {
                this.outcome = None;
                cx.notify();
            })
            .detach();
        }
        self.fields = Some(fields);
    }

    fn render_switch(&self, theme: &Theme, saved: &Telemetry, cx: &mut Context<Self>) -> gpui::Div {
        let row = widgets::card_row(theme, true);
        let title = tr(cx, export::enabled);
        let detail = match &saved.sending {
            Sending::Off => tr(cx, export::off),
            Sending::Ready => tr(cx, export::ready),
            Sending::Sent { at } => {
                let at = chrono::DateTime::from_timestamp_millis(*at).unwrap_or_default();
                let time = at.with_timezone(&chrono::Local).format("%H:%M").to_string();
                tr(cx, |l| export::sent(l, time.as_str()))
            }
            Sending::Failing { problem: found } => problem(*found, cx),
        };
        let failing = matches!(saved.sending, Sending::Failing { .. });
        let row = row
            .children(failing.then(|| status_icon(theme, Status::Warning)))
            .child(widgets::row_copy(theme, &title, &detail));
        if saved.environment.is_some() {
            return row;
        }
        let on = saved.enabled;
        row.child(
            widgets::toggle_switch(theme, on, "diagnostics-export-switch")
                .id("diagnostics-export-switch")
                .role(gpui::Role::Switch)
                .aria_label(title)
                .aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .tab_index(0)
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.switch(cx))),
        )
    }

    fn render_fields(
        &self,
        theme: &Theme,
        saved: &Telemetry,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::Div> {
        let Some(fields) = &self.fields else {
            return Vec::new();
        };
        let field = |title: String,
                     detail: String,
                     input: &Entity<TextInput>,
                     action: Option<AnyElement>| {
            widgets::card_row(theme, false)
                .child(widgets::row_copy(theme, &title, &detail))
                .children(action)
                .child(
                    widgets::input_box(theme, input.clone())
                        .flex_none()
                        .w(px(280.0)),
                )
        };
        let headers_detail = if saved.has_headers {
            export::headers_saved
        } else {
            export::headers_detail
        };
        let remove = saved.has_headers.then(|| {
            widgets::text_action(theme, ActionTone::Outlined, tr(cx, export::headers_remove))
                .id("diagnostics-export-forget")
                .tab_index(0)
                .role(gpui::Role::Button)
                .on_click(cx.listener(|this, _, _, cx| this.remove_headers(cx)))
                .into_any_element()
        });
        vec![
            field(
                tr(cx, export::address),
                tr(cx, export::address_detail),
                &fields.address,
                None,
            ),
            field(
                tr(cx, export::headers),
                tr(cx, headers_detail),
                &fields.headers,
                remove,
            ),
        ]
    }
}

impl Render for Collector {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.fields(window, cx);
        let Some(saved) = self.settings.clone() else {
            return div();
        };
        let theme = Theme::of(cx).for_settings_surface();
        let mut card = widgets::section_card(&theme)
            .mt_0()
            .child(self.render_switch(&theme, &saved, cx));
        match &saved.environment {
            Some(address) => {
                let set = tr(cx, |l| export::environment(l, address.as_str()));
                card = card.child(note(&theme, false, set));
            }
            None => card = card.children(self.render_fields(&theme, &saved, cx)),
        }
        card = card.children(self.outcome.as_ref().map(|outcome| {
            let (status, copy) = match outcome {
                Ok(copy) => (Status::Fine, copy),
                Err(copy) => (Status::Problem, copy),
            };
            widgets::card_row(&theme, false)
                .child(status_icon(&theme, status))
                .child(widgets::row_copy(&theme, copy, ""))
        }));
        let save = self.unsaved(cx).then(|| {
            widgets::text_action(&theme, ActionTone::Solid, tr(cx, export::save))
                .id("diagnostics-export-save")
                .tab_index(0)
                .role(gpui::Role::Button)
                .on_click(cx.listener(|this, _, _, cx| this.save_typed(cx)))
        });
        let test = widgets::text_action(
            &theme,
            ActionTone::Filled,
            tr(
                cx,
                if self.testing {
                    export::testing
                } else {
                    export::test
                },
            ),
        )
        .id("diagnostics-export-test")
        .tab_index(0)
        .role(gpui::Role::Button)
        .when(self.testing, |el| el.opacity(0.5))
        .on_click(cx.listener(|this, _, _, cx| this.test(cx)));
        let actions = div().flex().gap(px(6.0)).child(test).children(save);
        widgets::group_with_action(
            &theme,
            tr(cx, export::title),
            tr(cx, export::description),
            Some(actions.into_any_element()),
        )
        .child(card)
    }
}
