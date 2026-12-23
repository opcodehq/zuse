//! Reading and answering Linear and Jira issues through the accounts connected
//! as plugins. Credentials stay with the plugin service; tool and argument
//! names are looked up in each server's own schemas because they change.
use async_trait::async_trait;
use serde_json::{Map, Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};
use zuse_protocol::{
    issue_tracker::{
        ASSIGNED, IssueComment, IssueLink, IssueReference, IssueTracker, IssueTrigger, LABELED,
        TrackedIssue, is_issue_key,
    },
    plugins::PluginToolRequest,
};

const PAGE: usize = 50;
const MAX_PAGES: usize = 10;
/// The tools each tracker is used through, newest name first. A long tool list
/// is cut short by the plugin service, so one that is missing is searched for.
const LINEAR_TOOLS: [&[&str]; 4] = [
    &["ListIssues"],
    &["RetrieveEntities", "get_issue"],
    &["PostComment", "save_comment", "create_comment"],
    &["UpdateIssue", "save_issue"],
];
const JIRA_TOOLS: [&[&str]; 7] = [
    &["getAccessibleAtlassianResources"],
    &["searchJiraIssuesUsingJql"],
    &["getJiraIssue"],
    &["listJiraIssueComments"],
    &["addOrEditJiraIssueComment", "addCommentToJiraIssue"],
    &["listJiraIssueTransitions", "getTransitionsForJiraIssue"],
    &["transitionJiraIssue"],
];

/// The connected account's plugin tools, with no chat behind them.
#[async_trait]
pub trait IssueTools: Send + Sync {
    async fn request(&self, request: &PluginToolRequest) -> anyhow::Result<Value>;
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum TrackerError {
    #[error("{name} isn't connected.", name = .0.name())]
    NotConnected(IssueTracker),
    #[error("{name} needs you to sign in again.", name = .0.name())]
    NeedsAuth(IssueTracker),
    #[error("The connected {name} account can't {1}.", name = .0.name())]
    Unsupported(IssueTracker, &'static str),
    #[error("{name} refused: {1}", name = .0.name())]
    Refused(IssueTracker, String),
    #[error("Couldn't reach {name}. {1}", name = .0.name())]
    Unavailable(IssueTracker, String),
}
impl TrackerError {
    /// The tracker somebody has to connect, or sign in to again.
    pub fn account(&self) -> Option<IssueTracker> {
        match self {
            Self::NotConnected(kind) | Self::NeedsAuth(kind) => Some(*kind),
            _ => None,
        }
    }
}
type Result<T> = std::result::Result<T, TrackerError>;

struct Site {
    id: String,
    url: String,
}
/// One tracker, as the connected account sees it.
pub struct Tracker {
    kind: IssueTracker,
    tools: Arc<dyn IssueTools>,
    /// Tool addresses by [`plain`] name.
    addresses: HashMap<String, String>,
    schemas: Mutex<HashMap<String, Option<Map<String, Value>>>>,
    sites: Vec<Site>,
}
pub struct Found {
    pub issues: Vec<TrackedIssue>,
    /// False when more issues match than were read.
    pub complete: bool,
}

/// Tool, argument and field names without case or separators.
fn plain(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}
fn failure(kind: IssueTracker, error: &anyhow::Error) -> TrackerError {
    use zuse_plugins::PluginError as E;
    let text = format!("{error:#}");
    if text.contains("plugin_needs_auth") {
        return TrackerError::NeedsAuth(kind);
    }
    match error.downcast_ref::<E>() {
        Some(E::SignedOut) => TrackerError::NotConnected(kind),
        Some(E::Rejected { status, .. }) if (400..500).contains(status) && *status != 429 => {
            TrackerError::Refused(kind, text)
        }
        _ => TrackerError::Unavailable(kind, text),
    }
}
/// The data in an MCP tool result, or what the tool says went wrong.
fn unwrap(value: Value) -> std::result::Result<Value, String> {
    let texts: Vec<&str> = value["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| part["text"].as_str())
        .collect();
    if value["isError"] == true {
        let text = texts.join("\n");
        return Err(if text.is_empty() {
            "The request failed.".into()
        } else {
            zuse_automations::bounded_text(&text, 300)
        });
    }
    if value["structuredContent"].is_object() {
        return Ok(value["structuredContent"].clone());
    }
    let parse =
        |text: &str| serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()));
    if value["content"].is_array() {
        return Ok(parse(&texts.join("\n")));
    }
    Ok(match value {
        Value::String(text) => parse(&text),
        value => value,
    })
}
/// The input properties of a tool, wherever the service puts its schema.
fn properties(value: &Value, depth: usize) -> Option<Map<String, Value>> {
    let object = value.as_object()?;
    if depth > 5 {
        return None;
    }
    for (key, inner) in object {
        if plain(key).starts_with("input")
            && let Some(found) = properties(inner, depth + 1)
        {
            return Some(found);
        }
    }
    if let Some(found) = object.get("properties").and_then(Value::as_object) {
        return Some(found.clone());
    }
    object
        .iter()
        .filter(|(key, _)| !plain(key).starts_with("output"))
        .find_map(|(_, inner)| properties(inner, depth + 1))
}
fn unauthorized(text: &str) -> bool {
    let text = text.to_lowercase();
    ["unauthorized", "invalid_token", "authentication required"]
        .iter()
        .any(|sign| text.contains(sign))
}

impl Tracker {
    pub async fn connect(kind: IssueTracker, tools: Arc<dyn IssueTools>) -> Result<Self> {
        let rows = tools
            .request(&PluginToolRequest::List)
            .await
            .map_err(|e| failure(kind, &e))?;
        let ids: &[&str] = match kind {
            IssueTracker::Linear => &["linear"],
            IssueTracker::Jira => &["jira", "atlassian"],
        };
        let mut addresses = HashMap::new();
        let mut refused = None;
        let mut rows: Vec<&Value> = rows.as_array().into_iter().flatten().collect();
        // "Assigned to me" means this person, not whoever shared an account.
        rows.sort_by_key(|row| row["owner"] != "personal");
        let wanted: &[&[&str]] = match kind {
            IssueTracker::Linear => &LINEAR_TOOLS,
            IssueTracker::Jira => &JIRA_TOOLS,
        };
        for row in rows {
            let of = |key: &str| row[key].as_str().unwrap_or_default().to_owned();
            let (id, label, connection) = (of("pluginId"), of("label"), of("connectionId"));
            if connection.is_empty()
                || !ids.iter().any(|name| id == *name || plain(&label) == *name)
            {
                continue;
            }
            let queries = std::iter::once((None, label.clone())).chain(
                wanted
                    .iter()
                    .map(|names| (Some(names), format!("{label} {}", names[0]))),
            );
            for (names, query) in queries {
                if names.is_some_and(|names| {
                    names
                        .iter()
                        .any(|name| addresses.contains_key(&plain(name)))
                }) {
                    continue;
                }
                let found = match tools.request(&PluginToolRequest::Search { query }).await {
                    Ok(found) => found,
                    Err(error) => {
                        refused = Some(failure(kind, &error));
                        break;
                    }
                };
                for tool in found.as_array().into_iter().flatten() {
                    if let Some(address) = tool["address"].as_str()
                        && address.contains(&connection)
                        && let Some(name) = address.rsplit('.').next()
                    {
                        addresses
                            .entry(plain(name))
                            .or_insert_with(|| address.to_owned());
                    }
                }
                if addresses.is_empty() {
                    break;
                }
            }
            if !addresses.is_empty() {
                break;
            }
        }
        if addresses.is_empty() {
            return Err(refused.unwrap_or(TrackerError::NotConnected(kind)));
        }
        let mut tracker = Self {
            kind,
            tools,
            addresses,
            schemas: Mutex::new(HashMap::new()),
            sites: vec![],
        };
        if kind == IssueTracker::Jira {
            tracker.sites = tracker.read_sites().await?;
        }
        Ok(tracker)
    }
    async fn read_sites(&self) -> Result<Vec<Site>> {
        let value = self
            .call(
                &["getAccessibleAtlassianResources"],
                "list its sites",
                vec![],
            )
            .await?;
        let mut sites: Vec<Site> = Vec::new();
        for row in rows(&value, |row| {
            row["id"].is_string() && row["url"].is_string()
        }) {
            // A site that was only granted Confluence can't search issues.
            if row["scopes"].as_array().is_some_and(|scopes| {
                let jira = |scope: &Value| scope.as_str().is_some_and(|s| s.contains("jira"));
                !scopes.is_empty() && !scopes.iter().any(jira)
            }) {
                continue;
            }
            let id = row["id"].as_str().unwrap_or_default();
            if !sites.iter().any(|site| site.id == id) {
                sites.push(Site {
                    id: id.into(),
                    url: row["url"]
                        .as_str()
                        .unwrap_or_default()
                        .trim_end_matches('/')
                        .into(),
                });
            }
        }
        if sites.is_empty() {
            return Err(TrackerError::Unsupported(self.kind, "see any Jira site"));
        }
        Ok(sites)
    }
    fn address(&self, names: &[&str]) -> Option<&String> {
        names
            .iter()
            .find_map(|name| self.addresses.get(&plain(name)))
    }
    async fn schema(&self, address: &str) -> Result<Option<Map<String, Value>>> {
        let known = self
            .schemas
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(address)
            .cloned();
        if let Some(known) = known {
            return Ok(known);
        }
        let value = self
            .tools
            .request(&PluginToolRequest::Schema {
                address: address.into(),
            })
            .await
            .map_err(|e| failure(self.kind, &e))?;
        let found = properties(&value, 0);
        self.schemas
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(address.into(), found.clone());
        Ok(found)
    }
    /// Call the first of `names` the server has. Each argument lists the names
    /// it goes by; one the server doesn't take is left out.
    async fn call(
        &self,
        names: &[&str],
        doing: &'static str,
        arguments: Vec<(&[&str], Value)>,
    ) -> Result<Value> {
        let address = self
            .address(names)
            .ok_or(TrackerError::Unsupported(self.kind, doing))?;
        let schema = self.schema(address).await?;
        let mut chosen = Map::new();
        for (aliases, value) in arguments {
            let name = match &schema {
                Some(schema) => aliases.iter().find(|alias| schema.contains_key(**alias)),
                None => aliases.first(),
            };
            if let Some(name) = name {
                let object = schema
                    .as_ref()
                    .is_some_and(|schema| schema[*name]["type"] == "object");
                let value = match object && value.is_string() {
                    true => json!({ "id": value }),
                    false => value,
                };
                chosen.insert((*name).into(), value);
            }
        }
        let value = self
            .tools
            .request(&PluginToolRequest::Call {
                address: address.clone(),
                arguments: chosen,
            })
            .await
            .map_err(|e| failure(self.kind, &e))?;
        unwrap(value).map_err(|text| match unauthorized(&text) {
            true => TrackerError::NeedsAuth(self.kind),
            false => TrackerError::Refused(self.kind, text),
        })
    }

    /// Issues that satisfy `event` of `rules`, changed since `since` (ms) when given.
    pub async fn find(
        &self,
        rules: &IssueTrigger,
        event: &str,
        since: Option<i64>,
    ) -> Result<Found> {
        let mut found = match self.kind {
            IssueTracker::Jira => self.find_jira(rules, event, since).await?,
            IssueTracker::Linear => self.find_linear(rules, event, since).await?,
        };
        found.issues.retain(|issue| {
            let labels: Vec<&str> = issue.labels.iter().map(String::as_str).collect();
            rules.matches(event, issue.project(), &labels, &issue.status)
        });
        Ok(found)
    }
    async fn find_jira(
        &self,
        rules: &IssueTrigger,
        event: &str,
        since: Option<i64>,
    ) -> Result<Found> {
        let list = |values: &[String]| {
            values
                .iter()
                .map(|v| {
                    format!(
                        "\"{}\"",
                        v.trim().replace('\\', "\\\\").replace('"', "\\\"")
                    )
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut jql = match event {
            ASSIGNED => "assignee = currentUser() AND statusCategory != Done".to_owned(),
            LABELED => format!(
                "labels in ({}) AND statusCategory != Done",
                list(&rules.labels)
            ),
            _ => format!("status in ({})", list(&rules.statuses)),
        };
        if !rules.projects.is_empty() {
            jql = format!("project in ({}) AND {jql}", list(&rules.projects));
        }
        if let Some(since) = since {
            // Relative: absolute times in a query are in the user's own timezone.
            let minutes = ((crate::now_ms() - since).max(0) / 60_000) + 1;
            jql.push_str(&format!(" AND updated >= \"-{minutes}m\""));
        }
        jql.push_str(" ORDER BY updated DESC");
        let mut all = Found {
            issues: vec![],
            complete: true,
        };
        let mut refused = vec![];
        'sites: for site in &self.sites {
            let mut page: Option<Value> = None;
            for number in 1.. {
                let mut arguments: Vec<(&[&str], Value)> = vec![
                    (&["cloudId"], json!(site.id)),
                    (&["jql"], json!(jql)),
                    (&["maxResults", "limit"], json!(PAGE)),
                    (
                        &["fields"],
                        json!(["summary", "status", "labels", "updated"]),
                    ),
                ];
                if let Some(page) = page.take() {
                    arguments.push((&["nextPageToken", "cursor"], page));
                }
                let found = self
                    .call(&["searchJiraIssuesUsingJql"], "search issues", arguments)
                    .await;
                let value = match found {
                    Ok(value) => value,
                    // Jira refuses a search naming a project or status the
                    // site doesn't have; another site may have it.
                    Err(error @ TrackerError::Refused(..)) => {
                        refused.push(error);
                        continue 'sites;
                    }
                    Err(error) => return Err(error),
                };
                let rows = rows(&value, |row| {
                    row["key"].is_string() && row["fields"].is_object()
                });
                let full = rows.len() >= PAGE;
                all.issues
                    .extend(rows.into_iter().filter_map(|row| jira_issue(row, site)));
                match field(&value, &["nextPageToken"], 3) {
                    Some(next) if number < MAX_PAGES && next.is_string() => {
                        page = Some(next.clone())
                    }
                    next => {
                        all.complete &= !next.is_some_and(Value::is_string)
                            && (!full || field(&value, &["isLast"], 3) == Some(&json!(true)));
                        break;
                    }
                }
            }
        }
        match refused.pop() {
            Some(error) if refused.len() + 1 == self.sites.len() => Err(error),
            _ => Ok(all),
        }
    }
    /// Newest change first, so reading stops at the first issue that hasn't
    /// changed since `since`: the filter itself only knows whole days.
    async fn find_linear(
        &self,
        rules: &IssueTrigger,
        event: &str,
        since: Option<i64>,
    ) -> Result<Found> {
        if self.address(&["RetrieveEntities"]).is_none() {
            return self.find_linear_flat(rules, event, since).await;
        }
        let names = |values: &[String]| -> Value {
            values.iter().map(|v| v.trim()).collect::<Vec<_>>().into()
        };
        // An issue already closed isn't new work, unless its status is what
        // the trigger waits for.
        let closed = json!({"$not": ["completed", "canceled", "duplicate"]});
        let filter = match event {
            ASSIGNED => json!({"assignee": {"$is": "current"}, "statusType": closed}),
            LABELED => json!({"labels": {"$any": names(&rules.labels)}, "statusType": closed}),
            _ => json!({"status": {"$is": names(&rules.statuses)}}),
        };
        let since = since.and_then(chrono::DateTime::from_timestamp_millis);
        let mut all = Found {
            issues: vec![],
            complete: true,
        };
        for number in 0.. {
            let arguments: Vec<(&[&str], Value)> = vec![
                (&["view"], json!({"type": "All"})),
                (&["filter"], filter.clone()),
                (&["orderBy"], json!("updatedAt")),
                (&["orderDirection"], json!("DESC")),
                (&["limit"], json!(PAGE)),
                (&["skip"], json!(number * PAGE)),
                (
                    &["select"],
                    json!({"identifier": true, "title": true, "url": true, "status": true,
                        "labels": true, "updatedAt": true}),
                ),
            ];
            let value = self
                .call(&["ListIssues"], "search issues", arguments)
                .await?;
            let rows = rows(&value, |row| {
                linear_key(row).is_some() && row["title"].is_string()
            });
            let full = rows.len() >= PAGE;
            let mut reached = false;
            for row in rows {
                let at = row["updatedAt"].as_str().unwrap_or_default();
                let at = chrono::DateTime::parse_from_rfc3339(at).ok();
                reached = since.zip(at).is_some_and(|(since, at)| at < since);
                if reached {
                    break;
                }
                all.issues.extend(linear_issue(row));
            }
            let more = field(&value, &["hasMore"], 3)
                .and_then(Value::as_bool)
                .unwrap_or(full);
            if reached || !more {
                break;
            }
            if number + 1 == MAX_PAGES {
                all.complete = false;
                break;
            }
        }
        Ok(all)
    }
    /// The issue's own ID, which writes ask for, and its status.
    async fn linear_target(&self, key: &str) -> Result<(String, String)> {
        let value = self
            .retrieve(key, json!({"identifier": true, "status": true}))
            .await?;
        let id = value["id"].as_str().ok_or_else(|| self.missing(key))?;
        Ok((id.into(), named(&value["status"])))
    }
    async fn retrieve(&self, key: &str, select: Value) -> Result<Value> {
        let value = self
            .call(
                &["RetrieveEntities"],
                "read issues",
                vec![
                    (&["entities"], json!([{"type": "Issue", "id": key}])),
                    (&["selectByType"], json!({"Issue": select})),
                ],
            )
            .await?;
        rows(&value, |row| linear_key(row).is_some())
            .first()
            .map(|row| (*row).clone())
            .ok_or_else(|| self.missing(key))
    }
    /// Servers that list one argument per filter instead of a view.
    async fn find_linear_flat(
        &self,
        rules: &IssueTrigger,
        event: &str,
        since: Option<i64>,
    ) -> Result<Found> {
        let filters: Vec<(&[&str], Value)> = match event {
            ASSIGNED => vec![(&["assignee"], json!("me"))],
            LABELED => rules
                .labels
                .iter()
                .map(|label| (&["label"][..], json!(label.trim())))
                .collect(),
            _ => rules
                .statuses
                .iter()
                .map(|status| (&["state", "status"][..], json!(status.trim())))
                .collect(),
        };
        let mut all = Found {
            issues: vec![],
            complete: true,
        };
        for filter in filters {
            let mut page: Option<Value> = None;
            for number in 1.. {
                let mut arguments: Vec<(&[&str], Value)> = vec![
                    filter.clone(),
                    (&["limit", "first"], json!(PAGE)),
                    (&["orderBy"], json!("updatedAt")),
                ];
                if let [team] = rules.projects.as_slice() {
                    arguments.push((&["team"], json!(team.trim().to_ascii_uppercase())));
                }
                if let Some(at) = since.and_then(chrono::DateTime::from_timestamp_millis) {
                    arguments.push((&["updatedAt"], json!(at.to_rfc3339())));
                }
                if let Some(page) = page.take() {
                    arguments.push((&["cursor", "after"], page));
                }
                let value = self
                    .call(&["list_issues"], "search issues", arguments)
                    .await?;
                let rows = rows(&value, |row| {
                    linear_key(row).is_some() && row["title"].is_string()
                });
                let full = rows.len() >= PAGE;
                all.issues.extend(
                    rows.into_iter()
                        // An issue already closed isn't new work, unless its
                        // status is what the trigger waits for.
                        .filter(|row| {
                            let kind = field(row, &["statusType"], 1)
                                .or_else(|| row["status"].get("type"))
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            event == zuse_protocol::issue_tracker::STATUS
                                || !matches!(kind, "completed" | "canceled" | "duplicate")
                        })
                        .filter_map(linear_issue),
                );
                let next = field(&value, &["nextCursor", "endCursor", "cursor"], 3)
                    .filter(|next| next.is_string());
                let more = field(&value, &["hasNextPage"], 3)
                    .and_then(Value::as_bool)
                    .unwrap_or(full);
                match next {
                    Some(next) if more && number < MAX_PAGES => page = Some(next.clone()),
                    _ => {
                        all.complete &= !more;
                        break;
                    }
                }
            }
        }
        Ok(all)
    }

    /// The whole issue: description, comments and links.
    pub async fn issue(&self, key: &str, site: Option<&str>) -> Result<TrackedIssue> {
        match self.kind {
            IssueTracker::Linear if self.address(&["RetrieveEntities"]).is_some() => {
                let select = json!({"identifier": true, "title": true, "url": true,
                    "status": true, "labels": true, "description": true,
                    "attachments": true, "relations": true,
                    "comments": {"select": {"body": true, "author": true, "createdAt": true}}});
                linear_issue(&self.retrieve(key, select).await?).ok_or_else(|| self.missing(key))
            }
            IssueTracker::Linear => {
                let id = json!(key);
                let row = self
                    .call(
                        &["get_issue"],
                        "read issues",
                        vec![
                            (&["id", "issueId"], id.clone()),
                            (&["includeRelations"], json!(true)),
                        ],
                    )
                    .await?;
                let row = rows(&row, |row| linear_key(row).is_some())
                    .into_iter()
                    .next()
                    .cloned()
                    .unwrap_or_default();
                let mut issue = linear_issue(&row).ok_or_else(|| self.missing(key))?;
                if issue.comments.is_empty() && self.address(&["list_comments"]).is_some() {
                    let value = self
                        .call(
                            &["list_comments"],
                            "read comments",
                            vec![(&["issueId", "issue", "id"], id)],
                        )
                        .await?;
                    issue.comments = comments(&value);
                }
                Ok(issue)
            }
            IssueTracker::Jira => {
                let mut refused = None;
                for at in self.sites.iter().filter(|at| {
                    site.is_none_or(|site| {
                        at.id == site || at.url.trim_start_matches("https://") == site
                    })
                }) {
                    match self.jira(key, at).await {
                        Ok(issue) => return Ok(issue),
                        Err(error @ TrackerError::Refused(..)) => refused = Some(error),
                        Err(error) => return Err(error),
                    }
                }
                Err(refused.unwrap_or_else(|| self.missing(key)))
            }
        }
    }
    async fn jira(&self, key: &str, site: &Site) -> Result<TrackedIssue> {
        let who = || -> Vec<(&[&str], Value)> {
            vec![
                (&["cloudId"], json!(site.id)),
                (&["issueIdOrKey", "issueKey"], json!(key)),
            ]
        };
        let mut arguments = who();
        arguments.push((
            &["fields"],
            json!([
                "summary",
                "status",
                "labels",
                "description",
                "comment",
                "issuelinks"
            ]),
        ));
        let value = self
            .call(&["getJiraIssue"], "read issues", arguments)
            .await?;
        let row = rows(&value, |row| {
            row["key"].is_string() && row["fields"].is_object()
        })
        .into_iter()
        .next()
        .cloned()
        .unwrap_or_default();
        let mut issue = jira_issue(&row, site).ok_or_else(|| self.missing(key))?;
        if issue.comments.is_empty() && self.address(&["listJiraIssueComments"]).is_some() {
            let value = self
                .call(&["listJiraIssueComments"], "read comments", who())
                .await?;
            issue.comments = comments(&value);
        }
        Ok(issue)
    }
    fn missing(&self, key: &str) -> TrackerError {
        TrackerError::Refused(self.kind, format!("{key} was not found."))
    }
    pub async fn named(&self, reference: &IssueReference) -> Result<TrackedIssue> {
        self.issue(&reference.key, reference.site.as_deref()).await
    }

    pub async fn comment(&self, key: &str, site: &str, body: &str) -> Result<()> {
        let body = json!(body);
        match self.kind {
            IssueTracker::Linear if self.address(&["PostComment"]).is_some() => {
                let (id, _) = self.linear_target(key).await?;
                let target = json!({"type": "Issue", "id": id});
                self.call(
                    &["PostComment"],
                    "comment on issues",
                    vec![(&["body"], body), (&["target"], target)],
                )
                .await
                .map(drop)
            }
            IssueTracker::Linear => self
                .call(
                    &["save_comment", "create_comment"],
                    "comment on issues",
                    vec![(&["issueId", "issue"], json!(key)), (&["body"], body)],
                )
                .await
                .map(drop),
            IssueTracker::Jira => self
                .call(
                    &["addOrEditJiraIssueComment", "addCommentToJiraIssue"],
                    "comment on issues",
                    vec![
                        (&["cloudId"], json!(site)),
                        (&["issueIdOrKey", "issueKey"], json!(key)),
                        (&["commentBody", "body", "comment"], body),
                    ],
                )
                .await
                .map(drop),
        }
    }
    /// Move the issue to `status`, unless it is there. Jira only offers what
    /// its workflow allows from where the issue is, which is never that status.
    pub async fn set_status(&self, key: &str, site: &str, status: &str) -> Result<()> {
        let status = status.trim();
        if self.kind == IssueTracker::Linear && self.address(&["RetrieveEntities"]).is_some() {
            let (id, now) = self.linear_target(key).await?;
            if now.eq_ignore_ascii_case(status) {
                return Ok(());
            }
            return self
                .call(
                    &["UpdateIssue"],
                    "change issues",
                    vec![
                        (&["issue"], json!({"id": id})),
                        (&["state"], json!({"name": status})),
                    ],
                )
                .await
                .map(drop);
        }
        if self.kind == IssueTracker::Linear {
            return self
                .call(
                    &["save_issue", "update_issue"],
                    "change issues",
                    vec![
                        (&["id", "issueId"], json!(key)),
                        (&["state", "status"], json!(status)),
                    ],
                )
                .await
                .map(drop);
        }
        let who = || -> Vec<(&[&str], Value)> {
            vec![
                (&["cloudId"], json!(site)),
                (&["issueIdOrKey", "issueKey"], json!(key)),
            ]
        };
        let mut arguments = who();
        arguments.push((&["fields"], json!(["status"])));
        let value = self
            .call(&["getJiraIssue"], "read issues", arguments)
            .await?;
        let row = rows(&value, |row| row["fields"]["status"].is_object());
        if row
            .first()
            .is_some_and(|row| named(&row["fields"]["status"]).eq_ignore_ascii_case(status))
        {
            return Ok(());
        }
        let value = self
            .call(
                &["listJiraIssueTransitions", "getTransitionsForJiraIssue"],
                "change statuses",
                who(),
            )
            .await?;
        let same = |value: &Value| {
            value
                .as_str()
                .is_some_and(|name| name.eq_ignore_ascii_case(status))
        };
        let moves = rows(&value, |row| {
            row["id"].is_string() && (row["to"].is_object() || row["name"].is_string())
        });
        let Some(id) = moves
            .iter()
            .find(|row| same(&row["to"]["name"]))
            .or_else(|| moves.iter().find(|row| same(&row["name"])))
            .map(|row| row["id"].clone())
        else {
            return Err(TrackerError::Refused(
                self.kind,
                format!("{key} can't move to {status} from where it is."),
            ));
        };
        let mut arguments = who();
        arguments.push((&["transition", "transitionId"], id));
        self.call(&["transitionJiraIssue"], "change statuses", arguments)
            .await
            .map(drop)
    }
}

/// The outermost objects `wanted` accepts, in order.
fn rows(value: &Value, wanted: impl Fn(&Value) -> bool + Copy) -> Vec<&Value> {
    fn visit<'a>(
        value: &'a Value,
        depth: usize,
        wanted: &impl Fn(&Value) -> bool,
        out: &mut Vec<&'a Value>,
    ) {
        if depth > 6 || out.len() >= 1_000 {
            return;
        }
        if value.is_object() && wanted(value) {
            out.push(value);
            return;
        }
        match value {
            Value::Array(items) => items.iter().for_each(|v| visit(v, depth + 1, wanted, out)),
            Value::Object(map) => map.values().for_each(|v| visit(v, depth + 1, wanted, out)),
            _ => {}
        }
    }
    let mut out = vec![];
    visit(value, 0, &wanted, &mut out);
    out
}
/// The first of `names` in the outer `depth` levels of objects.
fn field<'a>(value: &'a Value, names: &[&str], depth: usize) -> Option<&'a Value> {
    let object = value.as_object()?;
    names
        .iter()
        .find_map(|name| object.get(*name))
        .or_else(|| match depth {
            0 | 1 => None,
            _ => object
                .values()
                .find_map(|inner| field(inner, names, depth - 1)),
        })
}
/// A name given as text or as an object with a `name`.
fn named(value: &Value) -> String {
    value
        .as_str()
        .or(value["name"].as_str())
        .or(value["displayName"].as_str())
        .unwrap_or_default()
        .to_owned()
}
fn labels(value: &Value) -> Vec<String> {
    let list = value
        .as_array()
        .or(value["nodes"].as_array())
        .or(value["items"].as_array());
    list.into_iter()
        .flatten()
        .map(named)
        .filter(|name| !name.is_empty())
        .collect()
}
/// Markdown, or the plain text of an Atlassian document.
fn body(value: &Value) -> String {
    fn visit(node: &Value, out: &mut String) {
        if let Some(text) = node["text"].as_str() {
            out.push_str(text);
        }
        if let Some(url) = node["attrs"]["url"].as_str() {
            out.push_str(url);
        }
        for inner in node["content"].as_array().into_iter().flatten() {
            visit(inner, out);
            if node["type"] == "doc" {
                // Blocks stay apart as Markdown.
                out.truncate(out.trim_end().len());
                out.push_str("\n\n");
            }
        }
        let kind = node["type"].as_str().unwrap_or_default();
        if matches!(kind, "paragraph" | "heading" | "codeBlock" | "hardBreak")
            && !out.ends_with('\n')
        {
            out.push('\n');
        }
    }
    if let Some(text) = value.as_str() {
        return text.to_owned();
    }
    let mut out = String::new();
    visit(value, &mut out);
    out.trim().to_owned()
}
fn comments(value: &Value) -> Vec<IssueComment> {
    let mut all: Vec<(String, IssueComment)> = rows(value, |row| {
        !row["body"].is_null() && (row["id"].is_string() || row["author"].is_object())
    })
    .into_iter()
    .map(|row| {
        let author = [&row["author"], &row["user"]]
            .into_iter()
            .map(named)
            .find(|name| !name.is_empty())
            .unwrap_or_else(|| "Someone".into());
        let at = named(field(row, &["createdAt", "created"], 1).unwrap_or(&Value::Null));
        (
            at,
            IssueComment {
                author,
                body: body(&row["body"]),
            },
        )
    })
    .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all.into_iter().map(|(_, comment)| comment).collect()
}
fn jira_issue(row: &Value, site: &Site) -> Option<TrackedIssue> {
    let key = row["key"].as_str().filter(|key| is_issue_key(key))?;
    let fields = &row["fields"];
    let links = fields["issuelinks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|link| {
            let (issue, how) = [("inwardIssue", "inward"), ("outwardIssue", "outward")]
                .into_iter()
                .find_map(|(issue, how)| Some((link.get(issue)?, &link["type"][how])))?;
            let other = issue["key"].as_str()?;
            let title = issue["fields"]["summary"].as_str().unwrap_or_default();
            Some(IssueLink {
                title: format!("{} {other} {title}", how.as_str().unwrap_or("relates to"))
                    .trim()
                    .to_owned(),
                url: format!("{}/browse/{other}", site.url),
            })
        })
        .collect();
    Some(TrackedIssue {
        tracker: IssueTracker::Jira,
        key: key.into(),
        site: site.id.clone(),
        title: fields["summary"].as_str().unwrap_or(key).into(),
        url: format!("{}/browse/{key}", site.url),
        status: named(&fields["status"]),
        labels: labels(&fields["labels"]),
        description: body(&fields["description"]),
        comments: comments(&fields["comment"]),
        links,
    })
}
fn linear_key(row: &Value) -> Option<&str> {
    ["identifier", "id"]
        .into_iter()
        .find_map(|name| row[name].as_str().filter(|key| is_issue_key(key)))
}
fn linear_issue(row: &Value) -> Option<TrackedIssue> {
    let key = linear_key(row)?;
    let mut links: Vec<IssueLink> = vec![];
    for name in ["attachments", "links", "documents"] {
        for link in rows(&row[name], |link| link["url"].is_string()) {
            let url = link["url"].as_str().unwrap_or_default();
            links.push(IssueLink {
                title: link["title"].as_str().unwrap_or(url).into(),
                url: url.into(),
            });
        }
    }
    // Either grouped by what they are, or a list that says it of each.
    let grouped = row["relations"].as_object().into_iter().flatten();
    let listed = row["relations"].as_array().into_iter().flatten();
    let related = grouped
        .map(|(name, inner)| (name.as_str(), inner))
        .chain(listed.map(|one| (one["relationType"].as_str().unwrap_or("related"), one)));
    for (name, inner) in related {
        for other in rows(inner, |other| linear_key(other).is_some()) {
            links.push(IssueLink {
                title: format!(
                    "{name}: {} {}",
                    linear_key(other).unwrap_or_default(),
                    other["title"].as_str().unwrap_or_default()
                )
                .trim()
                .to_owned(),
                url: other["url"].as_str().unwrap_or_default().into(),
            });
        }
    }
    Some(TrackedIssue {
        tracker: IssueTracker::Linear,
        key: key.into(),
        site: String::new(),
        title: row["title"].as_str().unwrap_or(key).into(),
        url: row["url"].as_str().unwrap_or_default().into(),
        status: [&row["status"], &row["state"]]
            .into_iter()
            .map(named)
            .find(|name| !name.is_empty())
            .unwrap_or_default(),
        // A grouped label is listed as "Area › Frontend" and named "Frontend".
        labels: labels(&row["labels"])
            .iter()
            .filter_map(|name| name.rsplit(" › ").next())
            .map(str::to_owned)
            .collect(),
        description: body(&row["description"]),
        comments: comments(&row["comments"]),
        links,
    })
}

/// The issue somebody named, from whichever connected tracker has it.
pub async fn look_up(
    reference: &IssueReference,
    tools: Arc<dyn IssueTools>,
) -> Result<TrackedIssue> {
    let mut last = None;
    for kind in IssueTracker::ALL {
        if reference.tracker.is_some_and(|named| named != kind) {
            continue;
        }
        let found = async {
            Tracker::connect(kind, tools.clone())
                .await?
                .named(reference)
                .await
        };
        match found.await {
            Ok(issue) => return Ok(issue),
            // Say what a connected tracker said rather than that the other
            // one isn't connected.
            Err(error) => {
                if last.is_none() || !matches!(error, TrackerError::NotConnected(_)) {
                    last = Some(error);
                }
            }
        }
    }
    Err(last.unwrap_or(TrackerError::NotConnected(IssueTracker::Linear)))
}
