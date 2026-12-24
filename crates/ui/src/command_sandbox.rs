//! What each computer says about its command sandbox, shared by the access
//! menu and Settings. The engine decides and enforces it.
use crate::state::AppState;
use gpui::{App, Entity, Global, SharedString};
use std::collections::{HashMap, HashSet};
use zuse_protocol::command_sandbox::{
    CommandSandboxChange, CommandSandboxQuery, CommandSandboxStatus,
};
use zuse_rpc::methods;

/// A computer, `None` for this one, and the chat asked about: an Intern's has
/// no sandbox.
type Id = (Option<String>, Option<String>);

#[derive(Default)]
struct Sandboxes {
    known: HashMap<Id, CommandSandboxStatus>,
    asked: HashSet<Id>,
    saving: bool,
    failure: Option<SharedString>,
}
impl Global for Sandboxes {}

fn id(state: &Entity<AppState>, device: Option<String>, chat: Option<String>, cx: &App) -> Id {
    let device = device.filter(|device| state.read(cx).local_device_id.as_ref() != Some(device));
    (device, chat)
}

/// `None` until the computer answered, and for one that cannot say.
pub(crate) fn status(
    state: &Entity<AppState>,
    device: Option<String>,
    chat: Option<String>,
    cx: &App,
) -> Option<CommandSandboxStatus> {
    let id = id(state, device, chat, cx);
    cx.try_global::<Sandboxes>()?.known.get(&id).cloned()
}

pub(crate) fn saving(cx: &App) -> bool {
    cx.try_global::<Sandboxes>().is_some_and(|all| all.saving)
}
/// Why the last change did not take.
pub(crate) fn failure(cx: &App) -> Option<SharedString> {
    cx.try_global::<Sandboxes>()?.failure.clone()
}

/// Ask once, as soon as something wants to show the answer.
pub(crate) fn ensure(
    state: &Entity<AppState>,
    device: Option<String>,
    chat: Option<String>,
    cx: &mut App,
) {
    if state.read(cx).engine().is_none() {
        return;
    }
    let id = id(state, device.clone(), chat.clone(), cx);
    if cx.default_global::<Sandboxes>().asked.insert(id) {
        refresh(state, device, chat, cx);
    }
}

pub(crate) fn refresh(
    state: &Entity<AppState>,
    device: Option<String>,
    chat: Option<String>,
    cx: &mut App,
) {
    let id = id(state, device, chat, cx);
    let query = CommandSandboxQuery {
        chat_id: id.1.clone(),
    };
    let mut params = serde_json::to_value(query).unwrap();
    if let Some(device) = &id.0 {
        params["targetDeviceId"] = device.clone().into();
    }
    call(
        state,
        methods::GET_COMMAND_SANDBOX,
        params,
        cx,
        move |all, result| match result {
            Ok(status) => {
                all.known.insert(id, status);
            }
            // An older engine has no sandbox to report; the menu keeps its
            // ordinary wording.
            Err(error) => tracing::debug!(%error, "command sandbox status is unavailable"),
        },
    );
}

pub(crate) fn save(state: &Entity<AppState>, enabled: bool, cx: &mut App) {
    if saving(cx) || state.read(cx).engine().is_none() {
        return;
    }
    let all = cx.default_global::<Sandboxes>();
    all.saving = true;
    all.failure = None;
    let params = serde_json::to_value(CommandSandboxChange { enabled }).unwrap();
    call(
        state,
        methods::SET_COMMAND_SANDBOX,
        params,
        cx,
        |all, result| {
            all.saving = false;
            match result {
                Ok(status) => {
                    for ((device, _), known) in &mut all.known {
                        if device.is_none() {
                            known.enabled = status.enabled;
                        }
                    }
                    all.known.insert((None, None), status);
                }
                Err(error) => all.failure = Some(error.into()),
            }
        },
    );
}

fn call(
    state: &Entity<AppState>,
    method: &'static str,
    params: serde_json::Value,
    cx: &mut App,
    apply: impl FnOnce(&mut Sandboxes, Result<CommandSandboxStatus, String>) + 'static,
) {
    let Some(engine) = state.read(cx).engine().cloned() else {
        return;
    };
    cx.spawn(async move |cx| {
        let result = engine
            .client()
            .call(method, params)
            .await
            .map_err(|error| error.to_string())
            .and_then(|value| serde_json::from_value(value).map_err(|error| error.to_string()));
        cx.update(|cx| {
            apply(cx.default_global::<Sandboxes>(), result);
            cx.refresh_windows();
        })
    })
    .detach();
}
