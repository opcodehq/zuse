//! Reading the audit log: owners and admins only.
use super::*;
use crate::audit::{GROUPS, Schema};
use sqlx::{Postgres, QueryBuilder, Row};

/// Entries in one page of the list, at most.
const PAGE: i64 = 100;
/// Entries in one page of the export. The client asks until there are none.
const EXPORT_PAGE: i64 = 1000;

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Filter {
    /// Only entries after this one in the list: the cursor of the page
    /// before, `<time>.<id>`.
    pub before: Option<String>,
    pub limit: Option<i64>,
    /// Account id of the person.
    pub actor: Option<String>,
    /// Group names from [`GROUPS`], comma separated.
    pub action: Option<String>,
    /// Unix milliseconds, inclusive.
    pub from: Option<i64>,
    /// Unix milliseconds, exclusive.
    pub to: Option<i64>,
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/workspace/audit", get(list))
        .route("/v1/workspace/audit/export", get(export))
}

fn prefixes(action: &str) -> Result<Vec<&'static str>, ApiError> {
    let mut all = vec![];
    for name in action.split(',').filter(|name| !name.is_empty()) {
        let (_, prefixes) = GROUPS
            .iter()
            .find(|(group, _)| *group == name)
            .ok_or_else(|| ApiError::bad_request("workspace_audit_filter_invalid"))?;
        all.extend_from_slice(prefixes);
    }
    Ok(all)
}

fn cursor(text: &str) -> Result<(i64, i64), ApiError> {
    text.split_once('.')
        .and_then(|(at, id)| Some((at.parse().ok()?, id.parse().ok()?)))
        .ok_or_else(|| ApiError::bad_request("workspace_audit_filter_invalid"))
}

/// Entries of `organization` that match, newest first, and the cursor of the
/// next page when there is one.
async fn entries(
    state: &AppState,
    organization: &str,
    filter: &Filter,
    limit: i64,
) -> Result<(Vec<Value>, Option<String>), ApiError> {
    let groups = prefixes(filter.action.as_deref().unwrap_or(""))?;
    let before = filter.before.as_deref().map(cursor).transpose()?;
    let mut conn = state.store.pool.acquire().await?;
    let schema = audit::schema(&mut conn).await?;
    if schema == Schema::Missing {
        return Ok((vec![], None));
    }
    let mut query = QueryBuilder::<Postgres>::new(
        "SELECT event_id,created_at,jsonb_build_object('id',event_id,'actorId',actor_id,'membershipId',actor_membership_id,'action',action,'targetId',target_id,'reason',reason,'createdAt',created_at",
    );
    query.push(if schema == Schema::Current {
        ",'actorLabel',actor_label,'ip',ip,'client',client,'detail',detail)"
    } else {
        ",'detail','{}'::jsonb)"
    });
    query
        .push(" AS entry FROM zuse_workspace_audit_events WHERE organization_id=")
        .push_bind(organization);
    if let Some((at, id)) = before {
        query.push(" AND (created_at,event_id)<(").push_bind(at);
        query.push(",").push_bind(id).push(")");
    }
    if let Some(actor) = filter.actor.as_deref().filter(|id| !id.is_empty()) {
        query.push(" AND actor_id=").push_bind(actor);
    }
    if let Some(from) = filter.from {
        query.push(" AND created_at>=").push_bind(from);
    }
    if let Some(to) = filter.to {
        query.push(" AND created_at<").push_bind(to);
    }
    if !groups.is_empty() {
        query.push(" AND (");
        for (i, prefix) in groups.iter().enumerate() {
            query.push(if i == 0 { "" } else { " OR " });
            query.push("starts_with(action,").push_bind(*prefix);
            query.push(")");
        }
        query.push(")");
    }
    // By time and not by id: sign-ins are copied up to a minute after they
    // happened. One more than asked says whether another page exists.
    query
        .push(" ORDER BY created_at DESC,event_id DESC LIMIT ")
        .push_bind(limit + 1);
    let mut rows = query.build().fetch_all(&mut *conn).await?;
    drop(conn);
    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let next = match rows.last() {
        Some(row) if more => Some(format!(
            "{}.{}",
            row.try_get::<i64, _>("created_at")?,
            row.try_get::<i64, _>("event_id")?
        )),
        _ => None,
    };
    let mut entries = rows
        .into_iter()
        .map(|row| row.try_get("entry"))
        .collect::<Result<Vec<Value>, _>>()?;
    for entry in &mut entries {
        let action = entry["action"].as_str().unwrap_or("");
        entry["summary"] = json!(audit::summary(action, &entry["detail"]));
    }
    name_actors(state, &mut entries).await;
    Ok((entries, next))
}

/// Add `actorName` and `actorEmail`: names change, so they are looked up when
/// read. A person the directory no longer knows keeps their id.
async fn name_actors(state: &AppState, entries: &mut [Value]) {
    let ids: std::collections::BTreeSet<String> = entries
        .iter()
        .filter_map(|entry| entry["actorId"].as_str())
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect();
    let profiles = match state.store.workspace_directory.as_deref() {
        Some(directory) => super::chat_sharing::cached_profiles(directory, ids).await,
        None => Default::default(),
    };
    for entry in entries {
        let profile = entry["actorId"].as_str().and_then(|id| profiles.get(id));
        let author = profile.map(|profile| profile.author());
        let label = entry["actorLabel"].take();
        entry["actorName"] = author.as_ref().map_or(Value::Null, |a| a["name"].clone());
        entry["actorEmail"] = author.map_or(label, |a| a["email"].clone());
        if let Some(fields) = entry.as_object_mut() {
            fields.remove("actorLabel");
        }
    }
}

pub(super) async fn list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(filter): Query<Filter>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    let organization = workspace_security::organization(&access)?;
    let limit = filter.limit.unwrap_or(50).clamp(1, PAGE);
    let (mut events, next) = entries(&state, organization, &filter, limit).await?;
    for entry in &mut events {
        if let Some(agent) = entry["client"].as_str() {
            entry["client"] = json!(audit::client_label(agent));
        }
    }
    Ok(Json(json!({
        "events": events,
        "nextCursor": next,
        "groups": GROUPS.iter().map(|(id, _)| json!({"id": id, "label": audit::group_label(id)})).collect::<Vec<_>>(),
        "retentionDays": audit::RETENTION.as_secs() / 86_400,
    })))
}

/// One page of the matching entries as CSV. The first page has the header
/// row, so the pages are one file when joined.
async fn export(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(filter): Query<Filter>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    let organization = workspace_security::organization(&access)?;
    let limit = filter.limit.unwrap_or(EXPORT_PAGE).clamp(1, EXPORT_PAGE);
    let (events, next) = entries(&state, organization, &filter, limit).await?;
    let mut csv = String::new();
    if filter.before.is_none() {
        csv.push_str(
            "time,person,email,person_id,action,summary,target,target_id,ip,client,detail\r\n",
        );
        audit::record(&state, &access, Event::new("settings.audit.export")).await;
    }
    for entry in &events {
        csv.push_str(&line(entry));
    }
    Ok(Json(json!({"csv": csv, "nextCursor": next})))
}

fn line(entry: &Value) -> String {
    let text = |value: &Value| value.as_str().unwrap_or("").to_owned();
    let mut detail = entry["detail"].clone();
    let name = detail
        .as_object_mut()
        .and_then(|fields| fields.remove("name"))
        .unwrap_or(Value::Null);
    if let Some(reason) = entry["reason"].as_str().filter(|r| !r.is_empty()) {
        detail["reason"] = json!(reason);
    }
    let time = entry["createdAt"]
        .as_i64()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_default();
    let columns = [
        time,
        text(&entry["actorName"]),
        text(&entry["actorEmail"]),
        text(&entry["actorId"]),
        text(&entry["action"]),
        text(&entry["summary"]),
        text(&name),
        text(&entry["targetId"]),
        text(&entry["ip"]),
        text(&entry["client"]),
        if detail.as_object().is_none_or(|fields| fields.is_empty()) {
            String::new()
        } else {
            detail.to_string()
        },
    ];
    columns.map(|column| cell(&column)).join(",") + "\r\n"
}

/// Quote a cell when needed. A leading `=`, `+`, `-` or `@` gets an
/// apostrophe: spreadsheets run such text as a formula, and names and user
/// agents are chosen by other people.
fn cell(text: &str) -> String {
    let guarded = if text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{text}")
    } else {
        text.to_owned()
    };
    if guarded.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_are_quoted_and_never_run_as_formulas() {
        assert_eq!(cell("Ada Lovelace"), "Ada Lovelace");
        assert_eq!(cell("a \"b\", c"), "\"a \"\"b\"\", c\"");
        assert_eq!(
            cell("=HYPERLINK(\"http://x\")"),
            "\"'=HYPERLINK(\"\"http://x\"\")\""
        );
        assert_eq!(cell("+1"), "'+1");
    }

    #[test]
    fn every_filter_group_is_known_and_others_are_refused() {
        for (group, expected) in GROUPS {
            assert_eq!(&prefixes(group).unwrap(), expected);
        }
        assert_eq!(prefixes("").unwrap(), Vec::<&str>::new());
        assert_eq!(
            prefixes("signin,everything").unwrap_err().code,
            "workspace_audit_filter_invalid"
        );
    }
}
