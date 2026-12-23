//! What each computer says about its command sandbox, shared by the access
//! menu and Settings. The engine decides and enforces it.
use crate::{state::AppState, toast};
use gpui::{App, Entity, Global};
use std::collections::{HashMap, HashSet};
use zuse_protocol::command_sandbox::{CommandSandboxChange, CommandSandboxStatus};
use zuse_rpc::methods;

#[derive(Default)]
struct Sandboxes {
    known: HashMap<Option<String>, CommandSandboxStatus>,
    asked: HashSet<Option<String>>,
    saving: bool,
}
impl Global for Sandboxes {}

/// This computer is `None`, however the caller names it.
fn target(state: &Entity<AppState>, device: Option<String>, cx: &App) -> Option<String> {
    device.filter(|device| state.read(cx).local_device_id.as_ref() != Some(device))
}

/// `None` until the computer answered, and for one that cannot say.
pub(crate) fn status(
    state: &Entity<AppState>,
    device: Option<String>,
    cx: &App,
) -> Option<CommandSandboxStatus> {
    let target = target(state, device, cx);
    cx.try_global::<Sandboxes>()?.known.get(&target).cloned()
}

pub(crate) fn saving(cx: &App) -> bool {
    cx.try_global::<Sandboxes>().is_some_and(|all| all.saving)
}

/// Ask once per computer, as soon as something wants to show the answer.
pub(crate) fn ensure(state: &Entity<AppState>, device: Option<String>, cx: &mut App) {
    if state.read(cx).engine().is_none() {
        return;
    }
    let id = target(state, device.clone(), cx);
    if cx.default_global::<Sandboxes>().asked.insert(id) {
        refresh(state, device, cx);
    }
}

pub(crate) fn refresh(state: &Entity<AppState>, device: Option<String>, cx: &mut App) {
    call(state, device, None, cx);
}

pub(crate) fn save(state: &Entity<AppState>, enabled: bool, cx: &mut App) {
    if saving(cx) {
        return;
    }
    let change = CommandSandboxChange {
        enabled: Some(enabled),
        introduced: false,
    };
    call(state, None, Some(change), cx);
}

fn call(
    state: &Entity<AppState>,
    device: Option<String>,
    change: Option<CommandSandboxChange>,
    cx: &mut App,
) {
    let Some(engine) = state.read(cx).engine().cloned() else {
        return;
    };
    let target = target(state, device, cx);
    let writes = change
        .as_ref()
        .is_some_and(|change| change.enabled.is_some());
    let method = match change {
        Some(_) => methods::SET_COMMAND_SANDBOX,
        None => methods::GET_COMMAND_SANDBOX,
    };
    let mut params = serde_json::to_value(change.unwrap_or_default()).unwrap();
    if let Some(target) = &target {
        params["targetDeviceId"] = target.clone().into();
    }
    cx.default_global::<Sandboxes>().saving |= writes;
    let state = state.clone();
    cx.spawn(async move |cx| {
        let result = engine
            .client()
            .call(method, params)
            .await
            .map_err(|error| error.to_string())
            .and_then(|value| {
                serde_json::from_value::<CommandSandboxStatus>(value)
                    .map_err(|error| error.to_string())
            });
        cx.update(|cx| {
            if writes {
                cx.default_global::<Sandboxes>().saving = false;
            }
            match result {
                Ok(status) => {
                    let introduce = status.introduce;
                    cx.default_global::<Sandboxes>()
                        .known
                        .insert(target.clone(), status);
                    if introduce {
                        toast::info(
                            cx,
                            "Commands in your existing chats now run in a sandbox, unless the chat has full access.",
                        );
                        let seen = CommandSandboxChange {
                            enabled: None,
                            introduced: true,
                        };
                        call(&state, target, Some(seen), cx);
                    }
                }
                Err(error) if writes => {
                    toast::error(cx, format!("Couldn't change the sandbox: {error}"))
                }
                // An older engine has no sandbox to report; the menu keeps its
                // ordinary wording.
                Err(error) => tracing::debug!(%error, "command sandbox status is unavailable"),
            }
            cx.refresh_windows();
        })
    })
    .detach();
}
