//! Read-only catalog snapshots, never compute authority or agent credentials.
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
const PROJECTS: &str = zuse_protocol::methods::CLOUD_PROJECTS;
const LIST: &str = zuse_protocol::methods::CLOUD_WORKSPACES;
const MAX_CACHE_BYTES: usize = 256 * 1024;
const PROJECT_FIELDS: &[&str] = &[
    "projectId",
    "displayName",
    "repositoryIdentity",
    "repositoryUrl",
    "name",
    "title",
    "defaultBranch",
    "baseRef",
    "providerId",
    "environmentRevision",
    "environmentConfigured",
    "canCreate",
];
const WORKSPACE_FIELDS: &[&str] = &[
    "workspaceId",
    "projectId",
    "title",
    "branch",
    "state",
    "desiredState",
    "runtimeState",
    "initialSessionId",
    "chatId",
    "providerId",
    "updatedAt",
    "createdAt",
    "lastTeammateMessageAt",
    "rpcProtocol",
    "statusCode",
    // The agent id (never its connection) lets a saved row show
    // the right agent icon before the fresh list arrives.
    "agent",
];
pub(super) fn supports(method: &str) -> bool {
    matches!(method, PROJECTS | LIST)
}
fn namespace(origin: &str, account: &str, organization: Option<&str>, method: &str) -> String {
    zuse_cloud_projection::digest(
        &serde_json::to_vec(&(origin, account, organization, method)).unwrap(),
    )
}
/// How long a task archived here stays out of saved lists. A list read that
/// started before the server recorded the archive can land afterwards; it
/// must not put the row back on disk, where a restart would show it again.
const ARCHIVED_HOLD: Duration = Duration::from_secs(10 * 60);
static ARCHIVED: LazyLock<Mutex<HashMap<String, Instant>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
fn recently_archived(workspace: &str) -> bool {
    let mut archived = ARCHIVED.lock().unwrap_or_else(|e| e.into_inner());
    archived.retain(|_, at| at.elapsed() < ARCHIVED_HOLD);
    archived.contains_key(workspace)
}
/// A task was archived: drop it from the saved list now and keep it out of
/// lists saved over the next few minutes.
pub(super) fn archived(origin: &str, account: &str, organization: Option<&str>, workspace: &str) {
    ARCHIVED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(workspace.to_owned(), Instant::now());
    remove_workspace(origin, account, organization, workspace);
}
/// A task came back from the archive; saved lists may list it again.
pub(super) fn unarchived(workspace: &str) {
    ARCHIVED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(workspace);
}
fn without_workspace(mut saved: Value, workspace: &str) -> Value {
    if let Some(rows) = saved["workspaces"].as_array_mut() {
        rows.retain(|row| row["workspaceId"].as_str() != Some(workspace));
    }
    saved
}
fn snapshot(method: &str, value: &Value) -> Value {
    snapshot_without(method, value, &recently_archived)
}
fn clean_row(row: &Value, fields: &[&str]) -> Value {
    let mut clean = serde_json::Map::new();
    for key in fields {
        if let Some(value) = row.get(*key) {
            if value.is_string() || value.is_boolean() || value.is_number() || value.is_null() {
                clean.insert((*key).to_owned(), value.clone());
            }
        }
    }
    Value::Object(clean)
}
fn snapshot_without(method: &str, value: &Value, hidden: &dyn Fn(&str) -> bool) -> Value {
    let (rows, fields): (&Value, &[&str]) = if method == PROJECTS {
        (&value["data"]["projects"], PROJECT_FIELDS)
    } else {
        (&value["workspaces"], WORKSPACE_FIELDS)
    };
    let mut saved = vec![];
    let mut partial = false;
    let mut total_bytes = 32usize;
    for row in rows.as_array().into_iter().flatten() {
        if method == LIST && row["workspaceId"].as_str().is_some_and(hidden) {
            continue;
        }
        let clean = clean_row(row, fields);
        let row_bytes = serde_json::to_vec(&clean)
            .map(|v| v.len())
            .unwrap_or(MAX_CACHE_BYTES + 1);
        if total_bytes + row_bytes + 1 > MAX_CACHE_BYTES {
            partial = true;
            break;
        }
        total_bytes += row_bytes + 1;
        saved.push(clean);
    }
    if method == PROJECTS {
        json!({"data":{"projects":saved},"cachePartial":partial})
    } else {
        json!({"workspaces":saved,"cachePartial":partial})
    }
}
fn is_hidden_workspace(row: &Value, hidden: &dyn Fn(&str) -> bool) -> bool {
    let Some(id) = row["workspaceId"].as_str().filter(|id| !id.is_empty()) else {
        return true;
    };
    hidden(id)
        || matches!(row["desiredState"].as_str(), Some("archived" | "deleted"))
        || matches!(row["state"].as_str(), Some("archived" | "deleted"))
        || row["rpcProtocol"].as_str() != Some("zuse-rpc-v1")
}
fn apply_workspace_upsert(mut saved: Value, row: &Value, hidden: &dyn Fn(&str) -> bool) -> Value {
    let Some(id) = row["workspaceId"].as_str().filter(|id| !id.is_empty()) else {
        return saved;
    };
    if is_hidden_workspace(row, hidden) {
        return without_workspace(saved, id);
    }
    let clean = clean_row(row, WORKSPACE_FIELDS);
    let mut rows = saved["workspaces"].as_array().cloned().unwrap_or_default();
    if let Some(existing) = rows
        .iter_mut()
        .find(|candidate| candidate["workspaceId"].as_str() == Some(id))
    {
        *existing = clean;
    } else {
        rows.insert(0, clean);
    }
    let mut kept = Vec::with_capacity(rows.len());
    let mut partial = saved["cachePartial"] == true;
    let mut total_bytes = 32usize;
    for entry in rows {
        let entry_bytes = serde_json::to_vec(&entry)
            .map(|v| v.len())
            .unwrap_or(MAX_CACHE_BYTES + 1);
        if total_bytes + entry_bytes + 1 > MAX_CACHE_BYTES {
            partial = true;
            break;
        }
        total_bytes += entry_bytes + 1;
        kept.push(entry);
    }
    saved["workspaces"] = Value::Array(kept);
    saved["cachePartial"] = json!(partial);
    saved
}
pub(super) fn upsert_workspace(
    revision: u64,
    origin: &str,
    account: &str,
    organization: Option<&str>,
    row: &Value,
) {
    edit_workspaces(Some(revision), origin, account, organization, |saved| {
        apply_workspace_upsert(saved, row, &recently_archived)
    });
}
pub(super) fn remove_workspace(
    origin: &str,
    account: &str,
    organization: Option<&str>,
    workspace: &str,
) {
    edit_workspaces(None, origin, account, organization, |saved| {
        without_workspace(saved, workspace)
    });
}
fn edit_workspaces(
    expected_revision: Option<u64>,
    origin: &str,
    account: &str,
    organization: Option<&str>,
    edit: impl FnOnce(Value) -> Value,
) {
    let revision = REVISION.lock().unwrap();
    if expected_revision.is_some_and(|expected| expected != *revision) {
        return;
    }
    let key = namespace(origin, account, organization, LIST);
    if let Some(saved) = zuse_cloud_projection::protected_metadata::read(&key) {
        zuse_cloud_projection::protected_metadata::write(&key, &edit(saved));
    }
}
pub(super) fn read(origin: &str, account: &str, organization: Option<&str>, method: &str) -> Value {
    let mut value = zuse_cloud_projection::protected_metadata::read(&namespace(
        origin,
        account,
        organization,
        method,
    ))
    .unwrap_or_else(|| json!({"cacheMiss":true}));
    value["accountId"] = json!(account);
    value["organizationId"] = json!(organization);
    value["apiOrigin"] = json!(origin);
    value["provisional"] = json!(true);
    value
}
// Reads already in flight when access is withdrawn must not repopulate disk.
static REVISION: Mutex<u64> = Mutex::new(0);

pub(super) fn revision() -> u64 {
    *REVISION.lock().unwrap()
}
pub(super) fn store(
    revision: u64,
    origin: &str,
    account: &str,
    organization: Option<&str>,
    method: &str,
    value: &Value,
) {
    let current = REVISION.lock().unwrap();
    if revision == *current {
        zuse_cloud_projection::protected_metadata::write(
            &namespace(origin, account, organization, method),
            &snapshot(method, value),
        );
    }
}
pub(super) fn clear_all() {
    let mut revision = REVISION.lock().unwrap();
    *revision += 1;
    zuse_cloud_projection::protected_metadata::clear(None);
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_namespace_isolates_origin_actor_org_and_kind() {
        let base = namespace("https://a", "actor", None, PROJECTS);
        for other in [
            namespace("https://b", "actor", None, PROJECTS),
            namespace("https://a", "other", None, PROJECTS),
            namespace("https://a", "actor", Some("org"), PROJECTS),
            namespace("https://a", "actor", None, LIST),
        ] {
            assert_ne!(base, other);
        }
    }
    #[test]
    fn stored_catalog_has_no_credentials_authority_or_transcript_payloads() {
        let v = snapshot(
            PROJECTS,
            &json!({"data":{"projects":[{"projectId":"p","repositoryIdentity":"github.com/o/p","token":"secret","environment":{"secret":"hidden"}}]},"agentConnections":[{"credential":"secret"}]}),
        );
        assert_eq!(v["data"]["projects"][0]["projectId"], "p");
        let text = v.to_string();
        assert!(
            !text.contains("secret")
                && !text.contains("credential")
                && !text.contains("agentConnections")
        );
        let v = snapshot(
            LIST,
            &json!({"workspaces":[{"workspaceId":"w","state":"paused","agent":"codex","lastTeammateMessageAt":123,"agentConnectionId":"connection-secret","bootstrap":{"secret":"hidden"},"messages":["private text"]}]}),
        );
        assert_eq!(v["workspaces"][0]["state"], "paused");
        assert_eq!(v["workspaces"][0]["agent"], "codex");
        assert_eq!(v["workspaces"][0]["lastTeammateMessageAt"], 123);
        assert!(!v.to_string().contains("private text"));
        assert!(!v.to_string().contains("connection-secret"));
    }
    #[test]
    fn sidebar_cache_retains_200_workspaces_and_upserts_without_secrets() {
        let rows: Vec<Value> = (0..200)
            .map(|i| {
                json!({
                    "workspaceId": format!("ws-{i:04}"),
                    "projectId": "proj-1",
                    "title": format!("Task {i} with a typical workspace summary title"),
                    "branch": format!("nbr/task-{i}"),
                    "state": "paused",
                    "desiredState": "paused",
                    "initialSessionId": "sess-1",
                    "rpcProtocol": "zuse-rpc-v1",
                    "updatedAt": 1733700000000i64 + i * 1000,
                })
            })
            .collect();
        let snap = snapshot_without(LIST, &json!({ "workspaces": rows }), &|_| false);
        assert_eq!(snap["cachePartial"], false);
        assert_eq!(snap["workspaces"].as_array().unwrap().len(), 200);

        // Single-workspace upsert updates an existing row, inserts a new one, drops archived, and strips secrets.
        let updated = apply_workspace_upsert(
            snap,
            &json!({
                "workspaceId": "ws-0005",
                "title": "Renamed Task 5",
                "state": "ready",
                "rpcProtocol": "zuse-rpc-v1",
                "agentConnectionId": "secret-conn",
            }),
            &|_| false,
        );
        let row5 = updated["workspaces"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["workspaceId"] == "ws-0005")
            .unwrap();
        assert_eq!(row5["title"], "Renamed Task 5");
        assert_eq!(row5["state"], "ready");
        assert!(row5.get("agentConnectionId").is_none());

        let with_new = apply_workspace_upsert(
            updated,
            &json!({
                "workspaceId": "ws-new",
                "title": "Brand New",
                "state": "starting",
                "rpcProtocol": "zuse-rpc-v1",
            }),
            &|_| false,
        );
        assert_eq!(with_new["workspaces"][0]["workspaceId"], "ws-new");
        assert_eq!(with_new["workspaces"].as_array().unwrap().len(), 201);

        let after_archive = apply_workspace_upsert(
            with_new,
            &json!({
                "workspaceId": "ws-new",
                "desiredState": "archived",
                "state": "archived",
                "rpcProtocol": "zuse-rpc-v1",
            }),
            &|_| false,
        );
        assert_eq!(after_archive["workspaces"].as_array().unwrap().len(), 200);
    }
}
