//! Find MCP servers already configured in this computer's agent apps so a
//! person can bring them to their Zuse account instead of re-entering them.
//! Reads user-level configs only; nothing here writes or uploads.
use std::{collections::BTreeMap, path::Path};
use zuse_protocol::plugin_setup::DetectedServer;

const MAX_SERVERS: usize = 200;
const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;

fn read(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_CONFIG_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn strings(value: Option<&serde_json::Value>) -> Vec<String> {
    value
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn env_map(value: Option<&serde_json::Value>) -> BTreeMap<String, String> {
    value
        .and_then(serde_json::Value::as_object)
        .map(|env| {
            env.iter()
                .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_owned())))
                .collect()
        })
        .unwrap_or_default()
}

/// `{"mcpServers": {name: {command,args,env} | {type,url,headers}}}`, shared by Claude and Cursor.
fn json_servers(source: &str, text: &str) -> Vec<DetectedServer> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return vec![];
    };
    let Some(servers) = value.get("mcpServers").and_then(|v| v.as_object()) else {
        return vec![];
    };
    servers
        .iter()
        .filter_map(|(name, entry)| {
            let url = entry.get("url").and_then(|v| v.as_str()).map(str::to_owned);
            let command = entry
                .get("command")
                .and_then(|v| v.as_str())
                .map(str::to_owned);
            (url.is_some() || command.is_some()).then(|| DetectedServer {
                source: source.into(),
                name: name.clone(),
                command: if url.is_some() { None } else { command },
                args: strings(entry.get("args")),
                env: env_map(entry.get("env")),
                headers: env_map(entry.get("headers")),
                transport: entry
                    .get("type")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned),
                url,
            })
        })
        .collect()
}

fn string_table(value: Option<&toml::Value>) -> BTreeMap<String, String> {
    value
        .and_then(|v| v.as_table())
        .map(|t| {
            t.iter()
                .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_owned())))
                .collect()
        })
        .unwrap_or_default()
}

/// Codex `[mcp_servers.<name>]` tables with `command`, `args`, `env` or `url`
/// with `http_headers`. Headers and bearer tokens named by environment variable
/// resolve from `var` now, as Codex would at launch; unset ones are skipped.
fn codex_servers(text: &str, var: impl Fn(&str) -> Option<String>) -> Vec<DetectedServer> {
    let Ok(value) = text.parse::<toml::Table>() else {
        return vec![];
    };
    let Some(servers) = value.get("mcp_servers").and_then(|v| v.as_table()) else {
        return vec![];
    };
    servers
        .iter()
        .filter_map(|(name, entry)| {
            let entry = entry.as_table()?;
            let url = entry.get("url").and_then(|v| v.as_str()).map(str::to_owned);
            let command = entry
                .get("command")
                .and_then(|v| v.as_str())
                .map(str::to_owned);
            let args = entry
                .get("args")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let env = string_table(entry.get("env"));
            let mut headers = string_table(entry.get("http_headers"));
            if url.is_some() {
                for (header, name) in string_table(entry.get("env_http_headers")) {
                    if let Some(value) = var(&name) {
                        headers.insert(header, value);
                    }
                }
                if let Some(token) = entry
                    .get("bearer_token_env_var")
                    .and_then(|v| v.as_str())
                    .and_then(&var)
                {
                    headers.insert("Authorization".into(), format!("Bearer {token}"));
                }
            }
            (url.is_some() || command.is_some()).then(|| DetectedServer {
                source: "Codex".into(),
                name: name.clone(),
                command: if url.is_some() { None } else { command },
                args,
                env,
                headers: if url.is_some() {
                    headers
                } else {
                    BTreeMap::new()
                },
                transport: None,
                url,
            })
        })
        .collect()
}

/// Every user-level MCP server under `home`, deduplicated across apps by
/// name and target so the same server configured twice appears once.
pub fn discover(home: &Path) -> Vec<DetectedServer> {
    let mut found = discover_each(home);
    let mut seen = std::collections::BTreeSet::new();
    found.retain(|s| seen.insert((s.name.clone(), s.summary())));
    found.truncate(MAX_SERVERS);
    found
}

/// The MCP servers one app (`source`, as [`DetectedServer::source`] names
/// it) has configured under `home`, whether or not another app has the same.
pub fn discover_for(home: &Path, source: &str) -> Vec<DetectedServer> {
    let mut found = discover_each(home);
    found.retain(|server| server.source == source);
    found.truncate(MAX_SERVERS);
    found
}

fn discover_each(home: &Path) -> Vec<DetectedServer> {
    let mut found = Vec::new();
    if let Some(text) = read(&home.join(".claude.json")) {
        found.extend(json_servers("Claude", &text));
    }
    if let Some(text) = read(&home.join(".codex/config.toml")) {
        found.extend(codex_servers(&text, |name| std::env::var(name).ok()));
    }
    if let Some(text) = read(&home.join(".cursor/mcp.json")) {
        found.extend(json_servers("Cursor", &text));
    }
    found
}
