//! 1Password references on the way from a desktop field to the computer that
//! will read them.
use crate::{state::AppState, theme::Theme};
use gpui::{App, Entity, SharedString, Task};
use serde_json::Value;
use zuse_i18n::messages as msg;
use zuse_protocol::{
    capabilities::SECRET_REFERENCES_V1,
    methods,
    secret_reference::{
        CheckSecretReference, SecretProblem, SecretReferenceCheck, holds_reference,
    },
};
use zuse_viewport::{
    localization::message as tr,
    secret_reference::{Ask, ReferenceCheck},
};

/// A check for a field on this app's own surfaces.
pub(crate) fn field_check(ask: Ask) -> ReferenceCheck {
    ReferenceCheck::new(ask, |cx| Theme::of(cx).text_muted)
}

/// Asks `target`, or this computer, whether it can read `reference`.
pub(crate) fn ask(
    state: &Entity<AppState>,
    target: Option<String>,
    reference: String,
    cx: &mut App,
) -> Task<Result<SecretReferenceCheck, SharedString>> {
    if !supported(state.read(cx), target.as_deref()) {
        return Task::ready(Err(outdated(cx)));
    }
    let Some(engine) = state.read(cx).engine().cloned() else {
        return Task::ready(Ok(Err(SecretProblem::Failed).into()));
    };
    let mut params = serde_json::json!(CheckSecretReference { reference });
    if let Some(target) = target {
        params["targetDeviceId"] = target.into();
    }
    cx.spawn(async move |_| {
        engine
            .client()
            .call_as(methods::CHECK_SECRET_REFERENCE, params)
            .await
            .map_err(|error| error.to_string().into())
    })
}

/// Why `params` can't go to `target`: an engine from before references would
/// keep one as if it were the key.
pub(crate) fn refusal(
    state: &AppState,
    target: Option<&str>,
    params: &Value,
    cx: &App,
) -> Option<String> {
    (mentions_reference(params) && !supported(state, target)).then(|| outdated(cx).into())
}

fn supported(state: &AppState, target: Option<&str>) -> bool {
    match target {
        Some(device) => state.device_supports(device, SECRET_REFERENCES_V1),
        None => state
            .engine()
            .is_some_and(|engine| engine.engine_info().supports(SECRET_REFERENCES_V1)),
    }
}

fn mentions_reference(params: &Value) -> bool {
    match params {
        Value::String(text) => holds_reference(text),
        Value::Array(values) => values.iter().any(mentions_reference),
        Value::Object(values) => values.values().any(mentions_reference),
        _ => false,
    }
}

fn outdated(cx: &App) -> SharedString {
    tr(cx, msg::secrets::reference_outdated).into()
}
