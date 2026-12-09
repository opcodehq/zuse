use super::*;

pub(super) fn shadow_workspace_rows(
    connections: &mut [zuse_protocol::plugins::PluginConnection],
    personal: &[zuse_protocol::plugins::PluginConnection],
) {
    let names: std::collections::HashSet<String> = personal
        .iter()
        .map(|row| plugin_name_key(&row.label))
        .collect();
    for row in connections
        .iter_mut()
        .filter(|row| row.owner == "organization")
    {
        row.shadowed |= names.contains(&plugin_name_key(&row.label));
    }
}

/// Drops hosted workspace discovery entries whose plugin name a personal
/// (local) server uses. Hosted entries name their `owner` and `plugin`/`label`.
pub(super) fn without_shadowed(
    hosted: Result<serde_json::Value, PluginError>,
    personal: &[String],
) -> Result<serde_json::Value, PluginError> {
    if personal.is_empty() {
        return hosted;
    }
    let names: std::collections::HashSet<String> =
        personal.iter().map(|name| plugin_name_key(name)).collect();
    hosted.map(|value| match value {
        serde_json::Value::Array(entries) => serde_json::Value::Array(
            entries
                .into_iter()
                .filter(|entry| {
                    entry["owner"] != "workspace"
                        || !entry["plugin"]
                            .as_str()
                            .or(entry["label"].as_str())
                            .is_some_and(|name| names.contains(&plugin_name_key(name)))
                })
                .collect(),
        ),
        other => other,
    })
}

/// Discovery succeeds when either source answers; an error surfaces only when
/// neither contributed a result.
pub(super) fn merge(
    hosted: Result<serde_json::Value, PluginError>,
    local: Option<Result<serde_json::Value, PluginError>>,
) -> Result<serde_json::Value, PluginError> {
    let mut results = vec![];
    for value in [
        hosted.as_ref().ok(),
        local.as_ref().and_then(|r| r.as_ref().ok()),
    ]
    .into_iter()
    .flatten()
    {
        results.extend(value.as_array().cloned().unwrap_or_default());
    }
    if results.is_empty() {
        if let Err(error) = hosted {
            return Err(error);
        }
        if let Some(Err(error)) = local {
            return Err(error);
        }
    }
    Ok(serde_json::Value::Array(results))
}
