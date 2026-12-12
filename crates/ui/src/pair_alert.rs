//! Devices asking to connect over the tailnet. Every request needs the owner's
//! OK, so it is shown wherever they are: a card over every screen with Allow
//! and Deny, and a desktop notification when Zuse is in the background.
use crate::{settings::widgets, state::AppState, theme::Theme};
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use std::collections::HashSet;
use zuse_rpc::methods;

const POLL: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Default)]
struct PairAlerts {
    requests: Vec<Value>,
    /// Requests already announced, so each notifies once.
    announced: HashSet<String>,
}
impl Global for PairAlerts {}

/// One line on who is asking: their Tailscale account when known, and the code
/// that must match the one on their screen.
pub(crate) fn request_detail(request: &Value) -> String {
    let code = request["code"].as_str().unwrap_or_default();
    let source = match request["account"].as_str() {
        Some(account) if request["sameAccount"] == true => {
            format!("Over Tailscale · {account} (your account)")
        }
        Some(account) => format!("Over Tailscale · {account}, not your account"),
        None => format!(
            "Over Tailscale · {}",
            request["address"].as_str().unwrap_or_default()
        ),
    };
    format!("{source} · Code {code}")
}
pub(crate) fn request_title(request: &Value) -> String {
    format!(
        "{} wants to connect",
        request["name"].as_str().unwrap_or("A device")
    )
}

/// Watch the engine for requests for as long as the app runs.
pub fn start(state: Entity<AppState>, cx: &mut App) {
    cx.set_global(PairAlerts::default());
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(POLL).await;
            let Some(engine) = cx.update(|cx| state.read(cx).engine().cloned()) else {
                continue;
            };
            // Older hosts have no such method; nothing to show.
            let Ok(Value::Array(requests)) = engine
                .client()
                .call(methods::LIST_PAIR_REQUESTS, json!({}))
                .await
            else {
                continue;
            };
            let _ = cx.update(|cx| update(requests, cx));
        }
    })
    .detach();
}

fn update(requests: Vec<Value>, cx: &mut App) {
    let ids: Vec<String> = requests
        .iter()
        .filter_map(|r| r["id"].as_str().map(str::to_owned))
        .collect();
    let alerts = cx.global_mut::<PairAlerts>();
    let fresh: Vec<Value> = requests
        .iter()
        .filter(|r| {
            r["id"]
                .as_str()
                .is_some_and(|id| !alerts.announced.contains(id))
        })
        .cloned()
        .collect();
    let changed = alerts.requests != requests;
    alerts.announced.retain(|id| ids.contains(id));
    alerts.announced.extend(ids);
    alerts.requests = requests;
    if !fresh.is_empty() {
        let settings = crate::settings::current(cx);
        // A device waiting on the owner is worth a banner even with Zuse in front.
        if settings.notifications_enabled {
            for request in &fresh {
                crate::notify::post(
                    &request_title(request),
                    &request_detail(request),
                    Some(crate::notify::PAIR_REQUESTS_TARGET),
                );
            }
        }
    }
    if changed {
        cx.refresh_windows();
    }
}

fn answer(state: &Entity<AppState>, id: String, allow: bool, cx: &mut App) {
    cx.global_mut::<PairAlerts>()
        .requests
        .retain(|r| r["id"].as_str() != Some(id.as_str()));
    cx.refresh_windows();
    let Some(engine) = state.read(cx).engine().cloned() else {
        return;
    };
    cx.spawn(async move |cx| {
        let result = engine
            .client()
            .call(
                methods::ANSWER_PAIR_REQUEST,
                json!({"id": id, "allow": allow}),
            )
            .await;
        if let Err(error) = result {
            let _ = cx.update(|cx| crate::toast::error(cx, error.to_string()));
        }
    })
    .detach();
}

/// The waiting requests as cards in the top-right corner, or `None`.
pub(crate) fn render(state: &Entity<AppState>, cx: &mut App) -> Option<AnyElement> {
    let requests = cx.try_global::<PairAlerts>()?.requests.clone();
    if requests.is_empty() {
        return None;
    }
    let theme = Theme::of(cx).for_popup();
    let cards = requests
        .into_iter()
        .take(3)
        .enumerate()
        .map(|(index, request)| {
            let id = request["id"].as_str().unwrap_or_default().to_owned();
            let deny = id.clone();
            let (allow_state, deny_state) = (state.clone(), state.clone());
            let phone = matches!(request["platform"].as_str(), Some("ios" | "android"));
            div()
                .id(("pair-alert", index))
                .w(px(360.))
                .p(px(14.))
                .rounded(px(14.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
                .shadow_lg()
                .occlude()
                .flex()
                .flex_col()
                .gap(px(10.))
                .role(Role::Alert)
                .aria_label(SharedString::from(request_title(&request)))
                .child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .items_start()
                        .child(
                            zuse_viewport::remote_access_style::glyph(if phone {
                                "smartphone"
                            } else {
                                "laptop"
                            })
                            .size(px(18.))
                            .mt(px(1.))
                            .text_color(theme.text_muted),
                        )
                        .child(widgets::row_copy(
                            &theme,
                            &request_title(&request),
                            &format!(
                                "{}. Allow it only if the code on that device matches.",
                                request_detail(&request)
                            ),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            widgets::action_button(&theme, widgets::ActionTone::Quiet)
                                .id(("pair-alert-deny", index))
                                .role(Role::Button)
                                .px(px(12.))
                                .child("Deny")
                                .on_click(move |_, _, cx| {
                                    answer(&deny_state, deny.clone(), false, cx)
                                }),
                        )
                        .child(
                            widgets::action_button(&theme, widgets::ActionTone::Solid)
                                .id(("pair-alert-allow", index))
                                .role(Role::Button)
                                .px(px(12.))
                                .child("Allow")
                                .on_click(move |_, _, cx| {
                                    answer(&allow_state, id.clone(), true, cx)
                                }),
                        ),
                )
        });
    Some(
        div()
            .absolute()
            .top(px(52.))
            .right(px(16.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(cards)
            .into_any_element(),
    )
}
