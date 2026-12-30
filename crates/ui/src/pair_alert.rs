//! Devices asking to connect over the tailnet, and apps asking over Zuse Relay. Every request needs the owner's
//! OK, so it is shown wherever they are: a card over every screen with Allow
//! and Deny, and a desktop notification when Zuse is in the background.
mod app;

use crate::{settings::widgets, state::AppState, theme::Theme};
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use zuse_rpc::methods;

const ENGINE_WAIT: std::time::Duration = std::time::Duration::from_secs(1);
const RECONNECT_MIN: std::time::Duration = std::time::Duration::from_secs(2);
const RECONNECT_MID: std::time::Duration = std::time::Duration::from_secs(5);
const RECONNECT_MAX: std::time::Duration = std::time::Duration::from_secs(15);
const FALLBACK_POLL: std::time::Duration = std::time::Duration::from_secs(15);

fn next_reconnect_delay(current: std::time::Duration) -> std::time::Duration {
    if current < RECONNECT_MID {
        RECONNECT_MID
    } else {
        RECONNECT_MAX
    }
}

#[derive(Default)]
struct PairAlerts {
    requests: Vec<Value>,
    /// Requests already announced, so each notifies once.
    announced: HashSet<String>,
    /// What was picked for each waiting app.
    picks: HashMap<String, app::Pick>,
}
impl Global for PairAlerts {}

/// One line on who is asking: their Tailscale account when known, and the code
/// that must match the one on their screen.
pub(crate) fn request_detail(request: &Value) -> String {
    if app::is_app(request) {
        return app::detail(request);
    }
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
        let mut delay = RECONNECT_MIN;
        loop {
            let Some(engine) = cx.update(|cx| state.read(cx).engine().cloned()) else {
                delay = RECONNECT_MIN;
                cx.background_executor().timer(ENGINE_WAIT).await;
                continue;
            };
            match engine
                .client()
                .subscribe_checked(methods::WATCH_PAIR_REQUESTS, json!({"apps": true}))
                .await
            {
                Ok(mut stream) => {
                    delay = RECONNECT_MIN;
                    while let Some(value) = stream.recv().await {
                        let Value::Array(requests) = value else {
                            break;
                        };
                        let apps = cx.update(|cx| update(requests, cx));
                        for id in apps {
                            app::load(&engine, id, cx);
                        }
                    }
                }
                Err(zuse_rpc::RpcError::UnknownMethod(_)) => loop {
                    // Older hosts lack WatchPairRequests; fall back to slow polling.
                    match engine
                        .client()
                        .call(methods::LIST_PAIR_REQUESTS, json!({}))
                        .await
                    {
                        Ok(Value::Array(requests)) => {
                            cx.update(|cx| {
                                update(requests, cx);
                            });
                        }
                        Ok(_) => {}
                        Err(_) => break,
                    }
                    cx.background_executor().timer(FALLBACK_POLL).await;
                    let same = cx.update(|cx| {
                        state
                            .read(cx)
                            .engine()
                            .is_some_and(|current| current.same_connection(&engine))
                    });
                    if !same {
                        break;
                    }
                },
                Err(_) => {}
            }
            cx.background_executor().timer(delay).await;
            delay = next_reconnect_delay(delay);
        }
    })
    .detach();
}

/// Returns the apps that weren't waiting before.
fn update(requests: Vec<Value>, cx: &mut App) -> Vec<String> {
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
    alerts.picks.retain(|id, _| ids.contains(id));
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
                    cx,
                );
            }
        }
    }
    if changed {
        cx.refresh_windows();
    }
    fresh
        .iter()
        .filter(|request| app::is_app(request))
        .filter_map(|request| request["id"].as_str().map(str::to_owned))
        .collect()
}

fn answer(state: &Entity<AppState>, id: String, allow: bool, cx: &mut App) {
    let alerts = cx.global_mut::<PairAlerts>();
    let for_app = alerts
        .requests
        .iter()
        .any(|r| app::is_app(r) && r["id"].as_str() == Some(id.as_str()));
    alerts
        .requests
        .retain(|r| r["id"].as_str() != Some(id.as_str()));
    let pick = alerts.picks.remove(&id).unwrap_or_default();
    cx.refresh_windows();
    let Some(engine) = state.read(cx).engine().cloned() else {
        return;
    };
    cx.spawn(async move |cx| {
        let (method, params) = if for_app {
            (app::MANAGE, pick.answer(&id, allow))
        } else {
            (
                methods::ANSWER_PAIR_REQUEST,
                json!({"id": id, "allow": allow}),
            )
        };
        let result = engine.client().call(method, params).await;
        if let Err(error) = result {
            let _ = cx.update(|cx| crate::toast::error(cx, error.to_string()));
        }
    })
    .detach();
}

/// The waiting requests as cards in the top-right corner, or `None`.
pub(crate) fn render(state: &Entity<AppState>, cx: &mut App) -> Option<AnyElement> {
    let alerts = cx.try_global::<PairAlerts>()?;
    let (requests, picks) = (alerts.requests.clone(), alerts.picks.clone());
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
            let for_app = app::is_app(&request);
            let pick = picks.get(&id).cloned().unwrap_or_default();
            let ready = !for_app || pick.ready();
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
                            zuse_viewport::remote_access_style::glyph(if for_app {
                                "link"
                            } else if phone {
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
                                "{}. Allow it only if the code {} matches.",
                                request_detail(&request),
                                if for_app {
                                    "in your browser"
                                } else {
                                    "on that device"
                                },
                            ),
                        )),
                )
                .when(for_app, |card| {
                    card.child(app::choices(&theme, &request, &pick))
                })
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
                                .when(!ready, |v| v.opacity(0.5).cursor_default())
                                .on_click(move |_, _, cx| {
                                    if ready {
                                        answer(&allow_state, id.clone(), true, cx)
                                    }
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
