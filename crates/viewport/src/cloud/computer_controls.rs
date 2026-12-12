//! Computer controls follow current task authority, separately from a diagnostic channel.
use serde_json::Value;
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Controls {
    pub stop: bool,
    pub sleep: bool,
    pub resume: bool,
    pub delete: bool,
}
pub(super) fn editable(target: &Value) -> bool {
    if target["taskCommandCanEdit"].is_boolean() {
        return target["taskCommandCanEdit"] == true;
    }
    target["runtimeRepairCanEdit"] == true || target["computerRecreationCanEdit"] == true
}

pub(super) fn available(
    target: &Value,
    live: bool,
    api_commands: bool,
    selected: bool,
    busy: bool,
) -> Controls {
    let state = target["state"].as_str().unwrap_or_default();
    let deleted = matches!(state, "deleting" | "deleted" | "archiving" | "archived");
    let held = ["runtimeRepair", "computerRecreation"].iter().any(|key| {
        target[*key]["operationId"].is_string()
            && target[*key]["state"]
                .as_str()
                .is_some_and(|state| state != "ready")
    });
    let edit = editable(target) && !deleted;
    let preparing = matches!(state, "queued" | "provisioning" | "setup" | "starting");
    Controls {
        stop: edit
            && !held
            && !busy
            && selected
            && (api_commands && (preparing || state == "ready") || live && state == "ready"),
        sleep: edit && !held && !busy && live && state == "ready",
        resume: edit
            && !held
            && !busy
            && !live
            && matches!(state, "paused" | "blocked" | "stopped" | "failed")
            && super::preparation::issue(target["statusCode"].as_str().unwrap_or_default())
                .is_none(),
        delete: edit && !busy,
    }
}
