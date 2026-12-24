//! Read-only catalog snapshots, never compute authority or agent credentials.
use super::cache_scope::CacheScope;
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
    "lastMessageAt",
    "lastTeammateMessageAt",
    "rpcProtocol",
    "statusCode",
    // The agent id (never its connection) lets a saved row show
    // the right agent icon before the fresh list arrives.
    "agent",
];
fn namespace(origin: &str, account: &str, organization: Option<&str>, method: &str) -> String {
    zuse_cloud_projection::digest(
        &serde_json::to_vec(&(origin, account, organization, method)).unwrap(),
    )
}
/// How long a task archived here stays out of saved lists. A list read that
/// started before the server recorded the archive can land afterwards; it
/// must not put the row back on disk, where a restart would show it again.
const ARCHIVED_HOLD: Duration = Duration::from_secs(10 * 60);
static ARCHIVED: LazyLock<Mutex<HashMap<(String, String), Instant>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
fn workspace_namespace(scope: CacheScope<'_>) -> String {
    namespace(scope.origin, scope.account, scope.organization, LIST)
}
fn recently_archived(namespace: &str, workspace: &str) -> bool {
    let mut archived = ARCHIVED.lock().unwrap_or_else(|e| e.into_inner());
    archived.retain(|_, at| at.elapsed() < ARCHIVED_HOLD);
    archived.contains_key(&(namespace.to_owned(), workspace.to_owned()))
}
/// A task was archived: drop it from the saved list now and keep it out of
/// lists saved over the next few minutes.
pub(super) fn archived(scope: CacheScope<'_>, revision: u64, workspace: &str) {
    scope.if_current(revision, || {
        ARCHIVED.lock().unwrap_or_else(|e| e.into_inner()).insert(
            (workspace_namespace(scope), workspace.to_owned()),
            Instant::now(),
        );
        edit_workspaces(scope, |saved| without_workspace(saved, workspace))
    });
}
/// A task came back from the archive; saved lists may list it again.
pub(super) fn unarchived(scope: CacheScope<'_>, revision: u64, workspace: &str) {
    scope.if_current(revision, || {
        ARCHIVED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(workspace_namespace(scope), workspace.to_owned()));
    });
}
fn without_workspace(mut saved: Value, workspace: &str) -> Value {
    if let Some(rows) = saved["workspaces"].as_array_mut() {
        rows.retain(|row| row["workspaceId"].as_str() != Some(workspace));
    }
    saved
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
        if method == LIST
            && (row["workspaceId"].as_str().is_some_and(hidden)
                || zuse_protocol::interns::is_computer_row(row))
        {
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
        // An Intern's computer is its Intern's, never a saved chat.
        || zuse_protocol::interns::is_computer_row(row)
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
pub(super) fn upsert_workspace(scope: CacheScope<'_>, revision: u64, row: &Value) {
    scope.if_current(revision, || {
        let key = workspace_namespace(scope);
        edit_workspaces(scope, |saved| {
            apply_workspace_upsert(saved, row, &|workspace| recently_archived(&key, workspace))
        })
    });
}
pub(super) fn remove_workspace(scope: CacheScope<'_>, revision: u64, workspace: &str) {
    scope.if_current(revision, || {
        edit_workspaces(scope, |saved| without_workspace(saved, workspace))
    });
}
fn edit_workspaces(scope: CacheScope<'_>, edit: impl FnOnce(Value) -> Value) {
    let key = workspace_namespace(scope);
    if let Some(saved) = zuse_cloud_projection::protected_metadata::read(&key) {
        zuse_cloud_projection::protected_metadata::write(&key, &edit(saved));
    }
}
pub(super) fn read(origin: &str, account: &str, organization: Option<&str>, method: &str) -> Value {
    let scope = CacheScope {
        origin,
        account,
        organization,
        hosted: false,
    };
    let mut value = scope
        .if_current(scope.revision(), || {
            zuse_cloud_projection::protected_metadata::read(&namespace(
                origin,
                account,
                organization,
                method,
            ))
        })
        .flatten()
        .unwrap_or_else(|| json!({"cacheMiss":true}));
    value["accountId"] = json!(account);
    value["organizationId"] = json!(organization);
    value["apiOrigin"] = json!(origin);
    value["provisional"] = json!(true);
    value
}
pub(super) fn store(scope: CacheScope<'_>, revision: u64, method: &str, value: &Value) {
    scope.if_current(revision, || {
        let key = namespace(scope.origin, scope.account, scope.organization, method);
        let snapshot = snapshot_without(method, value, &|workspace| {
            recently_archived(&key, workspace)
        });
        zuse_cloud_projection::protected_metadata::write(&key, &snapshot);
    });
}
/// The caller holds the scope revision lock.
pub(super) fn clear_scope(scope: CacheScope<'_>) {
    let workspace_namespace = workspace_namespace(scope);
    ARCHIVED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|(namespace, _), _| *namespace != workspace_namespace);
    for method in [PROJECTS, LIST] {
        let key = namespace(scope.origin, scope.account, scope.organization, method);
        zuse_cloud_projection::protected_metadata::clear(Some(&key));
    }
}
pub(super) fn clear_all() {
    super::cache_scope::invalidate_all(|| {
        ARCHIVED.lock().unwrap_or_else(|e| e.into_inner()).clear();
        zuse_cloud_projection::protected_metadata::clear(None)
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    /// An Intern's computer is never saved as a chat: not from a list, not
    /// from a single read of it.
    #[test]
    fn saved_chats_never_hold_a_intern_computer() {
        let intern = json!({"workspaceId":"intern-computer","state":"ready","desiredState":"ready",
            "rpcProtocol":"zuse-rpc-v1","computerPurpose":"intern","internId":"captain"});
        let chat = json!({"workspaceId":"chat","state":"ready","desiredState":"ready","rpcProtocol":"zuse-rpc-v1"});
        let saved = snapshot_without(LIST, &json!({"workspaces":[intern.clone(), chat]}), &|_| {
            false
        });
        let ids: Vec<_> = saved["workspaces"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["workspaceId"].clone())
            .collect();
        assert_eq!(ids, [json!("chat")]);
        let upserted = apply_workspace_upsert(saved, &intern, &|_| false);
        assert_eq!(upserted["workspaces"].as_array().unwrap().len(), 1);
    }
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
        let v = snapshot_without(
            PROJECTS,
            &json!({"data":{"projects":[{"projectId":"p","repositoryIdentity":"github.com/o/p","token":"secret","environment":{"secret":"hidden"}}]},"agentConnections":[{"credential":"secret"}]}),
            &|_| false,
        );
        assert_eq!(v["data"]["projects"][0]["projectId"], "p");
        let text = v.to_string();
        assert!(
            !text.contains("secret")
                && !text.contains("credential")
                && !text.contains("agentConnections")
        );
        let v = snapshot_without(
            LIST,
            &json!({"workspaces":[{"workspaceId":"w","state":"paused","agent":"codex","lastMessageAt":122,"lastTeammateMessageAt":123,"agentConnectionId":"connection-secret","bootstrap":{"secret":"hidden"},"messages":["private text"]}]}),
            &|_| false,
        );
        assert_eq!(v["workspaces"][0]["state"], "paused");
        assert_eq!(v["workspaces"][0]["agent"], "codex");
        assert_eq!(v["workspaces"][0]["lastMessageAt"], 122);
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
