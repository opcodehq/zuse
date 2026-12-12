//! Cloud phones: hosted iOS and Android phones the workspace's agents test
//! on. Read and changed through the account-bound host authority; the Revyl
//! key typed here only travels in the connect request.
use super::*;
use zuse_model::cloud_billing::usd;
use zuse_protocol::cloud_phones::{PhoneBilling, PhoneSettings};
use zuse_viewport::{cloud_settings::kit, settings_style as s};

/// The phone request in flight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PhoneCall {
    Read,
    Enable(bool),
    Connect,
    Disconnect,
}

/// Plain language for a cloud phones code found in `text` (an RPC error or
/// the settings' `reason`).
fn phone_message(text: &str) -> Option<&'static str> {
    const MESSAGES: [(&[&str], &str); 7] = [
        (
            &["cloud_phones_plan_required", "cloud_entitlement_required"],
            "Cloud phones need a paid Zuse cloud plan.",
        ),
        (
            &["cloud_phones_disabled"],
            "An admin turned off cloud phones for this workspace.",
        ),
        (
            &["cloud_billing_hold", "cloud_billing_period_missing"],
            "Paused: this workspace is out of credit or reached its spending cap.",
        ),
        (
            &["cloud_phones_unavailable"],
            "Cloud phones aren't available right now.",
        ),
        (
            &["cloud_phones_key_rejected"],
            "Revyl didn't accept that API key.",
        ),
        (&["cloud_phones_key_invalid"], "Enter a Revyl API key."),
        (
            &["cloud_phones_admin_required"],
            "Only workspace admins can change this.",
        ),
    ];
    MESSAGES
        .iter()
        .find(|(codes, _)| codes.iter().any(|code| text.contains(code)))
        .map(|(_, message)| *message)
}
fn phone_error(text: &str) -> String {
    phone_message(text).map_or_else(|| text.to_owned(), str::to_owned)
}
/// The service has no cloud phones at all: the card stays hidden.
fn phones_missing(text: &str) -> bool {
    text.contains("cloud_phones_missing") || text.contains("not_found") || text.contains("404")
}
/// "$5.40 an hour per phone, billed per minute from your Zuse credit", or
/// who bills phones when the workspace connected its own Revyl account.
fn rate_line(phones: &PhoneSettings) -> String {
    match (phones.billing, phones.own_key_hint.as_deref()) {
        (PhoneBilling::OwnKey, Some(hint)) => format!("Billed to your Revyl account (key {hint})"),
        (PhoneBilling::OwnKey, None) => "Billed to your Revyl account".into(),
        (PhoneBilling::Credits, _) => format!(
            "{} an hour per phone, billed per minute from your Zuse credit",
            usd(phones.rate_micros_per_minute.saturating_mul(60))
        ),
    }
}

impl CloudBillingPage {
    /// Reads the phone settings, or applies `call` and shows the settings it
    /// returns.
    pub(super) fn load_phones(&mut self, call: PhoneCall, cx: &mut Context<Self>) {
        if self.phone_task.is_some() {
            return;
        }
        let Some(owner) = active_owner(self.state.read(cx)) else {
            return;
        };
        let Some(engine) = crate::computers::local_engine(cx) else {
            return;
        };
        let (method, params) = match call {
            PhoneCall::Read => (methods::CLOUD_PHONE_SETTINGS, json!({})),
            PhoneCall::Enable(enabled) => (
                methods::CLOUD_PHONE_SETTINGS_UPDATE,
                json!({"enabled": enabled}),
            ),
            PhoneCall::Connect => {
                let key = self.phone_key.read(cx).value(cx).trim().to_owned();
                if key.is_empty() {
                    self.phone_error = Some(phone_error("cloud_phones_key_invalid"));
                    cx.notify();
                    return;
                }
                (methods::CLOUD_PHONE_KEY_CONNECT, json!({"apiKey": key}))
            }
            PhoneCall::Disconnect => (methods::CLOUD_PHONE_KEY_DISCONNECT, json!({})),
        };
        let read = call == PhoneCall::Read;
        if !read {
            self.phone_error = None;
        }
        self.phone_call = Some(call);
        let expected = owner.clone();
        let job = gpui_tokio::Tokio::spawn(cx, async move {
            engine
                .client()
                .call_scoped(method, request_params(&expected, params))
                .await
        });
        self.phone_task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if active_owner(this.state.read(cx)).as_ref() != Some(&owner) {
                    return;
                }
                this.phone_task = None;
                this.phone_call = None;
                match result {
                    Ok(Ok(value)) if bound(&value, &owner) => {
                        match serde_json::from_value::<PhoneSettings>(value["data"].clone()) {
                            Ok(phones) => {
                                if call == PhoneCall::Connect {
                                    this.phone_key
                                        .update(cx, |input, cx| input.set_value(String::new(), cx));
                                }
                                if !read {
                                    this.phone_error = None;
                                }
                                this.phones = Some(phones);
                            }
                            Err(_) => {
                                this.phone_error = Some(
                                    "Cloud phones returned an invalid response. Refresh to retry."
                                        .into(),
                                )
                            }
                        }
                    }
                    Ok(Err(error)) => {
                        let text = error.to_string();
                        if read && phones_missing(&text) {
                            this.phones = None;
                            this.phone_error = None;
                        } else {
                            this.phone_error = Some(phone_error(&text));
                        }
                    }
                    _ => {
                        this.phone_error = Some(if read {
                            "Could not load cloud phones. Refresh to retry.".into()
                        } else {
                            "The cloud phones request was interrupted. Refresh to check it.".into()
                        })
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The Billing page's "Cloud phones" card; `None` until the settings are
    /// read, or when the service offers no cloud phones.
    pub(super) fn phones_card(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let phones = self.phones.as_ref()?;
        let pending = self.phone_call;
        let busy = pending.is_some();
        let manage = phones.can_manage;
        let status = format!("{} of {} phones running", phones.running, phones.max_phones);
        let trailing = if manage {
            let on = match pending {
                Some(PhoneCall::Enable(enabled)) => enabled,
                _ => phones.enabled,
            };
            widgets::toggle_switch(theme, on, "cloud-phones-enabled")
                .id("cloud-phones-enabled")
                .debug_selector(|| "cloud-phones-enabled".to_owned())
                .role(Role::Switch)
                .tab_index(0)
                .aria_label("Cloud phones")
                .aria_toggled(if on { Toggled::True } else { Toggled::False })
                .when(busy, |v| v.opacity(0.6))
                .when(!busy, |v| v.cursor_pointer())
                .on_key_down(|event: &KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        cx.stop_propagation();
                    }
                })
                .on_click(
                    cx.listener(move |this, _, _, cx| this.load_phones(PhoneCall::Enable(!on), cx)),
                )
                .into_any_element()
        } else if phones.enabled {
            kit::pill("On", kit::Tone::Ready).into_any_element()
        } else {
            kit::pill("Off", kit::Tone::Neutral).into_any_element()
        };
        let mut card = div().flex().flex_col().child(kit::row_item(
            true,
            None,
            status,
            rate_line(phones),
            Some(trailing),
        ));
        if !phones.available {
            let reason = phones
                .reason
                .as_deref()
                .and_then(phone_message)
                .unwrap_or("Cloud phones aren't available right now.");
            card = card.child(s::row(false).child(kit::help(reason)));
        }
        if manage {
            let title = "Use your own Revyl account";
            let row =
                if phones.billing == PhoneBilling::OwnKey || phones.own_key_hint.is_some() {
                    let detail = phones.own_key_hint.as_deref().map_or_else(
                        || "Connected".into(),
                        |hint| format!("Connected (key {hint})"),
                    );
                    let disconnecting = pending == Some(PhoneCall::Disconnect);
                    kit::row_item(
                        false,
                        None,
                        title,
                        detail,
                        Some(
                            s::button(
                                "cloud-phones-disconnect",
                                if disconnecting {
                                    "Disconnecting…"
                                } else {
                                    "Disconnect"
                                },
                            )
                            .tab_index(if busy { -1 } else { 0 })
                            .when(busy, |v| v.opacity(0.5))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.load_phones(PhoneCall::Disconnect, cx)
                            }))
                            .into_any_element(),
                        ),
                    )
                } else {
                    let filled = !self.phone_key.read(cx).value(cx).trim().is_empty();
                    let connecting = pending == Some(PhoneCall::Connect);
                    kit::row_item(
                        false,
                        None,
                        title,
                        "Phones bill your Revyl account instead of Zuse credit.",
                        Some(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    s::field()
                                        .flex_none()
                                        .w(px(180.))
                                        .min_w_0()
                                        .px(px(10.))
                                        .child(self.phone_key.clone()),
                                )
                                .child(
                                    kit::primary_button(
                                        "cloud-phones-connect",
                                        if connecting {
                                            "Connecting…"
                                        } else {
                                            "Connect"
                                        },
                                        filled && !busy,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| this.load_phones(PhoneCall::Connect, cx),
                                    )),
                                )
                                .into_any_element(),
                        ),
                    )
                };
            card = card.child(row);
        }
        if let Some(error) = self.phone_error.as_deref() {
            card = card.child(
                s::row(false).child(
                    s::description_text(error.to_owned())
                        .text_color(s::destructive_text())
                        .flex_1()
                        .min_w_0(),
                ),
            );
        }
        Some(s::section(
            s::header(
                "Cloud phones",
                "Agents can test your iOS and Android apps on hosted phones.",
            ),
            card,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        PhoneBilling, PhoneSettings, phone_error, phone_message, phones_missing, rate_line,
    };
    fn settings(billing: PhoneBilling, hint: Option<&str>) -> PhoneSettings {
        PhoneSettings {
            enabled: true,
            can_manage: true,
            available: true,
            reason: None,
            billing,
            own_key_hint: hint.map(str::to_owned),
            rate_micros_per_minute: zuse_protocol::cloud_phones::RATE_MICROS_PER_MINUTE,
            max_phones: 3,
            running: 1,
        }
    }
    #[test]
    fn rate_line_names_the_hourly_price_or_the_connected_key() {
        assert_eq!(
            rate_line(&settings(PhoneBilling::Credits, None)),
            "$5.40 an hour per phone, billed per minute from your Zuse credit"
        );
        assert_eq!(
            rate_line(&settings(PhoneBilling::OwnKey, Some("…ab12"))),
            "Billed to your Revyl account (key …ab12)"
        );
    }
    #[test]
    fn phone_errors_read_as_plain_language() {
        assert_eq!(
            phone_error("Cloud didn't allow this (cloud_phones_admin_required)."),
            "Only workspace admins can change this."
        );
        assert_eq!(
            phone_message("cloud_entitlement_required"),
            Some("Cloud phones need a paid Zuse cloud plan.")
        );
        assert_eq!(phone_error("Something else."), "Something else.");
        assert!(phones_missing("not_found"));
        assert!(phones_missing("cloud_phones_missing"));
    }
}
