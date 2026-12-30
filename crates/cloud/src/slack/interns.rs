//! Server-owned channel bindings and coordinator delivery. No engine inbox polling.
use super::*;
use crate::intern_chat::questions::{Pending, dismissal};
use crate::runtime::messages::{NewMessage, Origin};
use axum::{
    Json,
    extract::{Query, State},
    http::HeaderMap,
};
use sqlx::Row;
use zuse_protocol::{
    interns::Intern,
    slack::{ChatLink, Persona},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Binding {
    workspace_id: String,
    #[serde(alias = "zapperId")]
    intern_id: String,
    team_id: Option<String>,
    channel_id: Option<String>,
    remove: Option<bool>,
}
// Capture the eligible bindings at ingress, but resolve names only after the
// worker authenticates the sender. Never fall back to a newly linked Intern.
#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct Route {
    workspace: String,
    id: String,
    number: i32,
}

fn task_after<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = text;
    for word in name.split_whitespace() {
        let end = rest
            .char_indices()
            .nth(word.chars().count())
            .map_or(rest.len(), |(i, _)| i);
        let (prefix, tail) = rest.split_at(end);
        if prefix.to_lowercase() != word.to_lowercase()
            || !tail.is_empty()
                && !tail.starts_with(|c: char| c.is_whitespace() || matches!(c, ':' | ','))
        {
            return None;
        }
        rest = tail.trim_start();
    }
    (!name.trim().is_empty()).then(|| rest.trim_start_matches([':', ',']).trim_start())
}

// A longer full name wins (e.g. Team Bot over Team). Equal names require
// the channel-local number. Never use a substring of the user's task.
fn select<'a>(text: &'a str, names: &[(Route, String)]) -> Result<Option<(usize, &'a str)>, ()> {
    let mut best: Option<(usize, &str)> = None;
    let mut tied = false;
    for (index, (route, name)) in names.iter().enumerate() {
        if let Some(task) = task_after(text, &route.number.to_string()) {
            return Ok(Some((index, task)));
        }
        if let Some(task) = task_after(text, name) {
            match best {
                Some((_, prior)) if task.len() > prior.len() => (),
                Some((_, prior)) if task.len() == prior.len() => tied = true,
                _ => {
                    best = Some((index, task));
                    tied = false;
                }
            }
        }
    }
    if tied {
        return Err(());
    }
    Ok(best)
}

fn menu(names: &[(Route, String)]) -> String {
    let mut message = String::from(
        "Which Intern should handle this? Mention @Zuse followed by a name or number and your task:",
    );
    for (route, name) in names {
        let label = name.split_whitespace().collect::<Vec<_>>().join(" ");
        message.push_str(&format!(
            "\n• {}. {}",
            route.number,
            label.chars().take(80).collect::<String>()
        ));
        if message.len() > 3200 {
            message.push_str("\n…");
            break;
        }
    }
    if let Some((first, _)) = names.first() {
        message.push_str(&format!(
            "\nExample: @Zuse {} check the failing tests",
            first.number
        ));
    }
    message
}

#[cfg(test)]
mod routing_tests {
    use super::*;
    #[test]
    fn full_names_numbers_and_ambiguity() {
        let mut choices: Vec<_> = ["Team", "Team Bot", "Écho"]
            .iter()
            .enumerate()
            .map(|(n, name)| {
                (
                    Route {
                        workspace: "ws".into(),
                        id: n.to_string(),
                        number: n as i32 + 1,
                    },
                    name.to_string(),
                )
            })
            .collect();
        assert_eq!(select("team   BOT: test", &choices), Ok(Some((1, "test"))));
        assert_eq!(select("écho, hello", &choices), Ok(Some((2, "hello"))));
        assert_eq!(select("Teams test", &choices), Ok(None));
        assert_eq!(select("21 test", &choices), Ok(None));
        assert_eq!(select("fix Team Bot", &choices), Ok(None));
        choices[2].1 = "TEAM BOT".into();
        assert_eq!(select("Team Bot test", &choices), Err(()));
        assert_eq!(select("3 test", &choices), Ok(Some((2, "test"))));
        assert!(menu(&choices).contains("@Zuse 1"));
    }
}

/// Who an Intern's messages are posted as.
pub(super) fn persona(workspace: &str, intern: &Intern) -> Persona {
    Persona {
        picture: crate::intern_chat::avatars::picture_path(workspace, intern),
        name: intern.config.name.chars().take(80).collect(),
        avatar: Some(zuse_protocol::presentation::intern_mascots::avatar_of(
            intern,
        )),
    }
}
impl Slack {
    pub(super) async fn cloud_intern(
        &self,
        access: &Access,
        workspace: &str,
        intern: &str,
    ) -> Result<Intern, ApiError> {
        crate::intern_chat::cloud_intern(&self.app, access, workspace, intern).await
    }
    /// Linking an Intern's channel changes what runs under its owner's
    /// accounts: only someone who may manage the Intern does it.
    async fn require_intern_manager(
        &self,
        access: &Access,
        workspace: &str,
    ) -> Result<(), ApiError> {
        let row: Value = crate::db::chat_row::optional(
            &self.pool,
            workspace,
            Some(&access.owner_id),
            crate::db::chat_row::Lock::None,
        )
        .await?
        .ok_or_else(|| ApiError::not_found("cloud_workspace_not_found"))?;
        crate::access::WorkspaceChat::from_row(&row)?
            .authorize(access, crate::access::ChatOperation::ManageIntern)
            .map_err(|_| ApiError::forbidden("zapper_owner_required"))
    }
    async fn binding_view(&self, access: &Access, q: &Binding) -> Result<Value, ApiError> {
        self.cloud_intern(access, &q.workspace_id, &q.intern_id)
            .await?;
        let rows = sqlx::query("SELECT z.team_id,i.team_name,z.channel_id,z.channel_name FROM zuse_rust_slack_zappers z JOIN zuse_rust_slack_installs i USING(team_id) WHERE z.workspace_id=$1 AND z.zapper_id=$2 AND z.account_id=$3 ORDER BY lower(z.channel_name), z.channel_id")
            .bind(&q.workspace_id).bind(&q.intern_id).bind(&access.owner_id).fetch_all(&self.pool).await?;
        let links: Vec<ChatLink> = rows
            .into_iter()
            .map(|r| ChatLink {
                team_id: r.get("team_id"),
                team_name: r.get("team_name"),
                channel_id: r.get("channel_id"),
                channel_name: r.get("channel_name"),
                thread_ts: String::new(),
                sync: true,
                permalink: None,
            })
            .collect();
        let link = links.first().cloned();
        let connected: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_slack_members WHERE account_id=$1 AND actor_id=$2)")
            .bind(&access.owner_id).bind(&access.actor.account_id).fetch_one(&self.pool).await?;
        let can_manage = self
            .require_intern_manager(access, &q.workspace_id)
            .await
            .is_ok();
        Ok(json!({"link":link,"links":links,"connected":connected,"canManage":can_manage}))
    }
    /// Only mentions and replies in threads already owned by this Intern route here.
    pub(super) async fn intern_event(
        &self,
        body: &Value,
        bot: &str,
    ) -> Result<Option<Event>, ApiError> {
        let candidate = http::event(body, bot).or_else(|| {
            // A mention in a thread also arrives as its own `app_mention`
            // event; taking both would send the request twice.
            if body["event"]["type"] != "app_mention"
                && body["event"]["text"]
                    .as_str()
                    .is_some_and(|text| text.contains(&format!("<@{bot}>")))
            {
                return None;
            }
            let reply = links::linked_reply(body, bot)?;
            // A reply to someone else in the thread is between people: the
            // Intern reads it with its next request there, not as one.
            if reply.between_people {
                return None;
            }
            let mut mention = body.clone();
            mention["event"]["type"] = json!("app_mention");
            if let Some(event) = mention["event"].as_object_mut() {
                event.remove("subtype");
            }
            let mut event = http::event(&mention, bot)?;
            event.thread = reply.thread;
            Some(event)
        });
        let Some(mut event) = candidate else {
            return Ok(None);
        };
        if body["event"]["type"] == "app_mention" {
            let routes = self.channel_routes(&event).await?;
            if !routes.is_empty() {
                event.intern_routes = routes;
                return Ok(Some(event));
            }
        }
        let row = sqlx::query("SELECT t.workspace_id,t.zapper_id FROM zuse_rust_slack_threads t JOIN zuse_rust_slack_zappers z USING(team_id,channel_id,workspace_id,zapper_id) WHERE t.team_id=$1 AND t.channel_id=$2 AND t.thread_ts=$3")
            .bind(&event.team).bind(&event.channel).bind(&event.thread).fetch_optional(&self.pool).await?;
        if let Some(row) = row {
            event.workspace = Some(row.get("workspace_id"));
            event.intern = Some(row.get("zapper_id"));
            return Ok(Some(event));
        }
        Ok(None)
    }
    /// What people said to each other in this thread since the Intern last
    /// took a request in it: the replies that mention someone and not Zuse,
    /// which never reached it. One line each, with readable names. With them,
    /// the files people attached in that time, from the thread's first
    /// message on. Best effort and bounded; empty when Slack can't be read.
    async fn between_people(
        &self,
        e: &Event,
        token: &str,
        bot: &str,
    ) -> (String, Vec<super::attachments::Incoming>) {
        let mut files = vec![];
        if e.thread == e.ts {
            return (String::new(), files);
        }
        let since: Option<String> = sqlx::query_scalar("SELECT max(message_ts) FROM zuse_rust_slack_jobs WHERE team_id=$1 AND channel_id=$2 AND thread_ts=$3 AND event_id<>$4 AND message_ts<$5")
            .bind(&e.team).bind(&e.channel).bind(&e.thread).bind(&e.id).bind(&e.ts)
            .fetch_one(&self.pool).await.ok().flatten();
        let query = json!({"channel":e.channel,"ts":e.thread,"oldest":since.as_deref().unwrap_or(&e.thread),"latest":e.ts,"inclusive":since.is_none(),"limit":BETWEEN_LIMIT});
        let Ok(page) = self.api(token, "conversations.replies", query).await else {
            return (String::new(), files);
        };
        let mut lines: Vec<String> = vec![];
        for message in page["messages"].as_array().into_iter().flatten() {
            let (Some(user), Some(text)) = (message["user"].as_str(), message["text"].as_str())
            else {
                continue;
            };
            if user == bot
                || message["bot_id"].as_str().is_some_and(|id| !id.is_empty())
                || message["ts"] == e.ts
            {
                continue;
            }
            let attached = super::attachments::attached(message);
            let names = super::attachments::named(&attached);
            files.extend(attached);
            if message["ts"] == e.thread || !super::mentions::addressed_to_others(text, bot) {
                continue;
            }
            lines.push(
                self.readable(token, &e.team, &format!("<@{user}>: {text}{names}"))
                    .await,
            );
        }
        // The most recent ones whole, within a budget; what is left out or
        // cut is said in the text, never dropped silently.
        (
            super::context::quoted_lines(lines, BETWEEN_BYTES, BETWEEN_LIMIT).join("\n"),
            files,
        )
    }
    async fn channel_routes(&self, e: &Event) -> Result<Vec<Route>, ApiError> {
        let rows = sqlx::query("SELECT z.workspace_id,z.zapper_id,z.route_number FROM zuse_rust_slack_zappers z JOIN zuse_rust_slack_installs i USING(team_id) WHERE z.team_id=$1 AND z.channel_id=$2 AND z.account_id=i.scope_owner ORDER BY z.route_number")
            .bind(&e.team).bind(&e.channel).fetch_all(&self.pool).await?;
        Ok(rows
            .into_iter()
            .map(|r| Route {
                workspace: r.get("workspace_id"),
                id: r.get("zapper_id"),
                number: r.get("route_number"),
            })
            .collect())
    }
    /// Whether a Slack user with no linked Zuse member is a person in the
    /// installed Slack workspace. Slack is asked once per request (`users.info`)
    /// and the answer rides with it. Bots and the app itself are ignored;
    /// guests and people from another team (Slack Connect) are outsiders.
    pub(super) async fn slack_sender(
        &self,
        e: &mut Event,
        token: &str,
        bot: &str,
    ) -> Result<SlackSender, ApiError> {
        if e.workspace_member {
            return Ok(SlackSender::Member);
        }
        if e.user == bot {
            return Ok(SlackSender::Ignored);
        }
        let user = match self
            .call(token, "users.info", json!({"user":e.user}))
            .await?
        {
            Ok(info) => info["user"].clone(),
            // Slack doesn't know them from this workspace.
            Err(_) => return Ok(SlackSender::Outsider),
        };
        let sender = sender_kind(&user, &e.team);
        if sender == SlackSender::Member {
            e.workspace_member = true;
        }
        Ok(sender)
    }
    /// What a request from an unlinked member of the installed Slack
    /// workspace runs as on `workspace`: the team Intern's owner, exactly as
    /// every turn of a team Intern does (`WorkspaceChat::acting_person`), so
    /// the owner's seat, plan and limits apply. A personal Intern stays its
    /// owner's alone.
    pub(super) async fn intern_owner_access(
        &self,
        scope_owner: &str,
        workspace: &str,
    ) -> Result<Access, ApiError> {
        let row: Value = crate::db::chat_row::optional(
            &self.pool,
            workspace,
            Some(scope_owner),
            crate::db::chat_row::Lock::None,
        )
        .await?
        .ok_or_else(|| ApiError::not_found("cloud_workspace_not_found"))?;
        let chat = crate::access::WorkspaceChat::from_row(&row)?;
        if !chat.team_intern() {
            return Err(ApiError::forbidden(PERSONAL_INTERN));
        }
        let owner = chat.runtime_actor()?;
        crate::access::for_member(
            &self.app,
            scope_owner,
            owner,
            chat.scope().organization_id(),
            "slack_intern_owner_access_denied",
        )
        .await
    }
    pub(super) async fn route_mention(
        &self,
        e: &mut Event,
        acting: Acting<'_>,
        routes: &[Route],
    ) -> Result<Option<String>, ApiError> {
        let current = self.channel_routes(e).await?;
        let mut names = Vec::new();
        let mut denied = None;
        // One permission check and snapshot read per computer, not per binding.
        let runtime = self.app.runtime.as_ref().ok_or_else(unavailable)?;
        let mut by_workspace = std::collections::HashMap::new();
        for route in routes {
            if !current.contains(route) {
                continue;
            }
            if !by_workspace.contains_key(&route.workspace) {
                // An unlinked sender sees each computer's Interns as its owner.
                let owner;
                let access = match acting {
                    Acting::Sender(access) => Ok(access),
                    Acting::Owner(scope_owner) => {
                        owner = self
                            .intern_owner_access(scope_owner, &route.workspace)
                            .await;
                        owner.as_ref().map_err(Clone::clone)
                    }
                };
                let snapshots = match access {
                    Ok(access) => runtime.workspace_interns(&route.workspace, access).await,
                    Err(error) => Err(error),
                };
                let snapshots = match snapshots {
                    Ok(snapshots) => snapshots,
                    Err(error) if error.status.is_client_error() => {
                        denied = Some(match acting {
                            Acting::Sender(_) => refusal(&error),
                            Acting::Owner(_) => unlinked_refusal(&error),
                        });
                        Vec::new()
                    }
                    Err(error) => return Err(error),
                };
                let labels = snapshots
                    .into_iter()
                    .map(|s| (s.intern.id, s.intern.config.name))
                    .collect::<std::collections::HashMap<_, _>>();
                by_workspace.insert(route.workspace.clone(), labels);
            }
            if let Some(label) = by_workspace[&route.workspace].get(&route.id) {
                names.push((route.clone(), label.clone()));
            }
        }
        if names.is_empty() {
            return Ok(Some(
                denied
                    .unwrap_or("This Intern is no longer linked to the channel.")
                    .into(),
            ));
        }
        // Resolve thread ownership here, after any earlier queued job in this thread.
        let thread: Option<(Option<String>,Option<String>)> = sqlx::query_as("SELECT workspace_id,zapper_id FROM zuse_rust_slack_threads WHERE team_id=$1 AND channel_id=$2 AND thread_ts=$3")
            .bind(&e.team).bind(&e.channel).bind(&e.thread).fetch_optional(&self.pool).await?;
        let selected = select(&e.text, &names);
        let (index, task) = if let Some((workspace, id)) = thread {
            let owner = names.iter().position(|(route, _)| {
                Some(&route.workspace) == workspace.as_ref() && Some(&route.id) == id.as_ref()
            });
            match (owner, selected) {
                (Some(i), Ok(None)) => (i, e.text.as_str()),
                (Some(i), Ok(Some((j, task)))) if i == j => (i, task),
                _ => {
                    return Ok(Some("This thread belongs to another conversation. Mention @Zuse in a new thread to switch Interns.".into()));
                }
            }
        } else {
            match selected {
                Ok(Some(selection)) => selection,
                Ok(None) if routes.len() == 1 && current.len() == 1 => (0, e.text.as_str()),
                _ => return Ok(Some(menu(&names))),
            }
        };
        let (route, _) = &names[index];
        e.workspace = Some(route.workspace.clone());
        e.intern = Some(route.id.clone());
        e.text = task.to_owned();
        Ok(None)
    }
    pub(super) async fn process_intern(
        &self,
        e: &mut Event,
        access: &Access,
        token: &str,
        bot: &str,
        phase: &str,
    ) -> Result<(), ApiError> {
        use zuse_protocol::cloud_task_commands as wire;
        let routes = std::mem::take(&mut e.intern_routes);
        if !routes.is_empty()
            && let Some(message) = self
                .route_mention(e, Acting::Sender(access), &routes)
                .await?
        {
            self.progress(e, token, &message).await?;
            return self.save(e, "done", 0).await;
        }
        let workspace = e.workspace.clone().ok_or_else(unavailable)?;
        let intern_id = e.intern.clone().ok_or_else(unavailable)?;
        // Recheck the binding and current computer access before every delivery.
        let bound: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_slack_zappers WHERE team_id=$1 AND channel_id=$2 AND workspace_id=$3 AND zapper_id=$4 AND account_id=$5)")
            .bind(&e.team).bind(&e.channel).bind(&workspace).bind(&intern_id).bind(&access.owner_id).fetch_one(&self.pool).await?;
        if !bound {
            return self.save(e, "done", 0).await;
        }
        // A refusal is never fixed by connecting Slack, so it never asks
        // for that.
        let intern = match self.cloud_intern(access, &workspace, &intern_id).await {
            Ok(z) => z,
            Err(error) if error.status.is_client_error() => {
                self.progress(e, token, refusal(&error)).await?;
                return self.save(e, "done", 0).await;
            }
            Err(error) => return Err(error),
        };
        e.persona = Some(persona(&workspace, &intern));
        if phase == "queued" {
            self.note_intern_mention(e).await?;
            self.acknowledge(e, token).await;
        }
        if phase == "finish" {
            let result = e
                .result
                .clone()
                .unwrap_or_else(|| "The task ended without a result.".into());
            self.deliver(e, token, &result).await?;
            return self.save(e, "done", 0).await;
        }
        if phase != "finish"
            && sqlx::query_scalar::<_, i64>(
                "SELECT created_at FROM zuse_rust_slack_jobs WHERE team_id=$1 AND event_id=$2",
            )
            .bind(&e.team)
            .bind(&e.id)
            .fetch_one(&self.pool)
            .await?
                < now() - 24 * 60 * 60 * 1000
        {
            e.result = Some("Status delivery timed out. Open Zuse to follow the task.".into());
            return self.save(e, "finish", 0).await;
        }
        if e.too_large {
            e.result = Some("This request is too long. Shorten it, or continue in Zuse.".into());
            return self.save(e, "finish", 0).await;
        }
        if phase == "queued" {
            if e.text.trim().is_empty() {
                if e.files.is_empty() {
                    e.result = Some("Mention Zuse with a request.".into());
                    return self.save(e, "finish", 0).await;
                }
                e.text = super::worker::FILES_ONLY.into();
            }
            // While the coordinator waits on a question, a reply in a thread
            // it is working in answers it instead of queueing behind it.
            let working: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_slack_threads WHERE team_id=$1 AND channel_id=$2 AND thread_ts=$3 AND workspace_id=$4 AND zapper_id=$5)")
                .bind(&e.team).bind(&e.channel).bind(&e.thread).bind(&workspace).bind(&intern_id).fetch_one(&self.pool).await?;
            let mut pending = if working {
                self.open_question(access, &workspace, &intern.coordinator_chat_id)
                    .await?
            } else {
                None
            };
            // The coordinator serves the whole channel: answer only a
            // question its turn for a request in this thread asked.
            if let Some(turn) = pending.as_ref().and_then(|p| p.turn.clone()) {
                if !self.asked_in_thread(e, &turn).await? {
                    pending = None;
                }
            } else {
                pending = None;
            }
            if let Some(pending) = pending {
                let command = format!("cloud-slack-{}", hash(&format!("{}:{}", e.team, e.id)));
                self.submit_answer(
                    &workspace,
                    access,
                    &intern.coordinator_chat_id,
                    &command,
                    pending,
                    &super::worker::answer_text(e),
                )
                .await?;
                return self.answered(e, token).await;
            }
            let author = self
                .api(token, "users.info", json!({"user":e.user}))
                .await
                .ok()
                .and_then(|v| {
                    v["user"]["profile"]["display_name"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .or(v["user"]["real_name"].as_str())
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| e.user.clone());
            let (between, files) = self.between_people(e, token, bot).await;
            super::attachments::add(&mut e.files, files);
            let channel_name: Option<String> = sqlx::query_scalar("SELECT channel_name FROM zuse_rust_slack_zappers WHERE team_id=$1 AND channel_id=$2 AND workspace_id=$3 AND zapper_id=$4")
                .bind(&e.team).bind(&e.channel).bind(&workspace).bind(&intern_id).fetch_optional(&self.pool).await?;
            e.text = zuse_protocol::slack::InternRequest {
                service: zuse_protocol::slack::Service::Slack,
                author: &author,
                team: &e.team,
                channel: &e.channel,
                // Linking stores the id when Slack gives no name.
                channel_name: channel_name.as_deref().filter(|name| *name != e.channel),
                thread: &e.thread,
                text: &e.text,
                between_people: Some(&between),
            }
            .prompt();
            if e.text.len() > wire::MAX_TEXT_BYTES {
                e.result =
                    Some("This request is too long. Shorten it, or continue in Zuse.".into());
                return self.save(e, "finish", 0).await;
            }
            e.session = Some(intern.coordinator_chat_id);
            let conflicting: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_slack_threads WHERE team_id=$1 AND channel_id=$2 AND thread_ts=$3 AND (workspace_id IS DISTINCT FROM $4 OR zapper_id IS DISTINCT FROM $5))")
                .bind(&e.team).bind(&e.channel).bind(&e.thread).bind(&workspace).bind(&intern_id).fetch_one(&self.pool).await?;
            if conflicting {
                e.result = Some("Mention Zuse in a new thread to talk to this Intern.".into());
                return self.save(e, "finish", 0).await;
            }
            sqlx::query("INSERT INTO zuse_rust_slack_threads(team_id,channel_id,thread_ts,account_id,actor_id,workspace_id,session_id,zapper_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT DO NOTHING")
                .bind(&e.team).bind(&e.channel).bind(&e.thread).bind(&access.owner_id).bind(&access.actor.account_id).bind(&workspace).bind(&e.session).bind(&intern_id).execute(&self.pool).await?;
            return self.save(e, "enqueue", 0).await;
        }
        let command = super::worker::request_command(e);
        let message = e
            .result_message
            .clone()
            .unwrap_or_else(|| format!("{command}-message"));
        let runtime = self.app.runtime.as_ref().ok_or_else(unavailable)?;
        if phase == "enqueue" {
            let step = super::attachments::Step::Store {
                access,
                workspace: &workspace,
            };
            if let Some(delay) = self.files_step(e, token, step).await {
                return self.save(e, "enqueue", delay).await;
            }
            runtime
                .accept_message(
                    &workspace,
                    access,
                    NewMessage {
                        session: e.session.clone().ok_or_else(unavailable)?,
                        command: command.clone(),
                        id: message,
                        input: wire::Input {
                            attachments: super::attachments::assets(e),
                            ..wire::Input::text(
                                e.text.clone() + &super::attachments::left_behind(&e.files),
                            )
                        },
                        origin: Origin::Chat,
                    },
                    now(),
                )
                .await?;
            // Accepted first: the question never closes without the message
            // that takes its place.
            self.pass_over_question(e, access, &workspace, &intern)
                .await?;
            self.note(
                e,
                token,
                super::worker::WORKING,
                "Task accepted. I’ll post the result here.",
            )
            .await?;
            return self.save(e, "poll", 3000).await;
        }
        let status_command = e
            .result_message
            .as_deref()
            .and_then(|id| id.strip_suffix("-message"))
            .unwrap_or(&command);
        let status = runtime
            .task_command_status(&workspace, access, status_command)
            .await?;
        let session = e.session.clone().ok_or_else(unavailable)?;
        match self.task_end(e, &workspace, &session, &status).await? {
            super::worker::TaskEnd::Going => {}
            super::worker::TaskEnd::Failed(text) => {
                e.result = Some(text.into());
                return self.save(e, "finish", 0).await;
            }
        }
        self.poll_result(
            e,
            access,
            token,
            &workspace,
            &e.session.clone().ok_or_else(unavailable)?,
            &message,
        )
        .await
    }
    /// The question the coordinator waits on. One that a message was put
    /// before counts as closed at once, not when the computer said so: an
    /// answer sent now is a message.
    async fn open_question(
        &self,
        access: &Access,
        workspace: &str,
        session: &str,
    ) -> Result<Option<Pending>, ApiError> {
        let Some(pending) = self.pending_question(access, workspace, session).await else {
            return Ok(None);
        };
        let dismissed: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND command_id=$2)")
            .bind(workspace).bind(dismissal(session, &pending.request_id)).fetch_one(&self.pool).await?;
        Ok((!dismissed).then_some(pending))
    }
    /// Whether the turn that asked works on an earlier request of `e`'s thread.
    async fn asked_in_thread(&self, e: &Event, turn: &str) -> Result<bool, ApiError> {
        let events: Vec<String> = sqlx::query_scalar("SELECT event_id FROM zuse_rust_slack_jobs WHERE team_id=$1 AND channel_id=$2 AND thread_ts=$3 AND event_id<>$4")
            .bind(&e.team).bind(&e.channel).bind(&e.thread).bind(&e.id).fetch_all(&self.pool).await?;
        Ok(events
            .iter()
            .any(|event| super::worker::request_turn(&e.team, event, turn)))
    }
    /// `e` was accepted and waits behind a question asked elsewhere, which
    /// may never be answered: the question closes and the message runs. Only
    /// for Codex, and never a permission. One asked in this very thread stays
    /// for the people in it.
    async fn pass_over_question(
        &self,
        e: &Event,
        access: &Access,
        workspace: &str,
        intern: &Intern,
    ) -> Result<(), ApiError> {
        if intern.config.coordinator_model.harness != "codex" {
            return Ok(());
        }
        let session = &intern.coordinator_chat_id;
        let Some(pending) = self.open_question(access, workspace, session).await? else {
            return Ok(());
        };
        let here = match &pending.turn {
            Some(turn) => {
                super::worker::request_turn(&e.team, &e.id, turn)
                    || self.asked_in_thread(e, turn).await?
            }
            None => false,
        };
        if here || !pending.only_asks() {
            return Ok(());
        }
        match crate::intern_chat::dismiss_question(
            &self.app,
            access,
            workspace,
            session,
            pending,
            now(),
        )
        .await
        {
            // The message is accepted: this is no answer to it.
            Err(error) if error.status.is_client_error() => {
                tracing::warn!(code = %error.code, "Question stays open before a Slack message");
                Ok(())
            }
            done => done,
        }
    }
}
/// Who a request to an Intern is checked as.
#[derive(Clone, Copy)]
pub(super) enum Acting<'a> {
    /// A linked member, with their own access.
    Sender(&'a Access),
    /// An unlinked person in the installed Slack workspace, acting as each
    /// routed team Intern's owner in this install's Zuse workspace.
    Owner(&'a str),
}
/// A Slack sender with no linked Zuse member.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum SlackSender {
    /// A person in the installed Slack workspace: they may message its team
    /// Interns.
    Member,
    /// A guest, someone from another Slack team, or a deactivated account.
    Outsider,
    /// A bot or app: never answered.
    Ignored,
}
/// Reads a `users.info` user. Only full members whose team is the installed
/// team count; Slack Connect people keep their own team's id.
pub(super) fn sender_kind(user: &Value, team: &str) -> SlackSender {
    if user["is_bot"] == true || user["is_app_user"] == true {
        return SlackSender::Ignored;
    }
    if user["team_id"].as_str() != Some(team)
        || user["deleted"] == true
        || user["is_restricted"] == true
        || user["is_ultra_restricted"] == true
        || user["is_stranger"] == true
    {
        return SlackSender::Outsider;
    }
    SlackSender::Member
}
/// Told to someone outside the installed Slack workspace who messages an
/// Intern: a guest or a person from another team.
pub(super) const OUTSIDER: &str = "Only members of this Slack workspace can message this Intern.";
/// Told to an unlinked person who messages a personal Intern.
pub(super) const PERSONAL: &str =
    "This is a personal Intern, so only the person who created it can message it.";
const PERSONAL_INTERN: &str = "slack_personal_intern";
/// Told to an unlinked person when the Intern's owner can't run it.
pub(super) fn unlinked_refusal(error: &ApiError) -> &'static str {
    if error.code == PERSONAL_INTERN {
        PERSONAL
    } else if error.status == axum::http::StatusCode::NOT_FOUND {
        "This Intern is no longer available. Link this channel to an Intern again from Zuse."
    } else {
        "This Intern's owner can't run it in their Zuse workspace right now, so it can't take requests."
    }
}
/// Told to a mapped member an Intern refuses. Every member of a team may talk
/// to its Interns, so this is someone outside it or an Intern that is gone.
pub(super) fn refusal(error: &ApiError) -> &'static str {
    if error.status == axum::http::StatusCode::NOT_FOUND {
        "This Intern is no longer available. Link this channel to an Intern again from Zuse."
    } else {
        "Only members of the Zuse workspace that owns this Intern can message it."
    }
}
pub(super) async fn get(
    State(s): State<Slack>,
    headers: HeaderMap,
    Query(q): Query<Binding>,
) -> Result<Json<Value>, ApiError> {
    let access = s.access(&headers).await?;
    Ok(Json(s.binding_view(&access, &q).await?))
}
pub(super) async fn change(
    State(s): State<Slack>,
    headers: HeaderMap,
    Json(q): Json<Binding>,
) -> Result<Json<Value>, ApiError> {
    let access = s.access(&headers).await?;
    let intern = s
        .cloud_intern(&access, &q.workspace_id, &q.intern_id)
        .await?;
    s.require_intern_manager(&access, &q.workspace_id).await?;
    if q.remove == Some(true) {
        if let Some(channel) = q.channel_id.as_deref() {
            sqlx::query("DELETE FROM zuse_rust_slack_zappers WHERE workspace_id=$1 AND zapper_id=$2 AND account_id=$3 AND channel_id=$4")
                .bind(&q.workspace_id).bind(&q.intern_id).bind(&access.owner_id).bind(channel).execute(&s.pool).await?;
        } else {
            // Older desktop clients omit channelId and only display the first channel
            // from `link`; remove only that primary binding so other linked channels stay intact.
            sqlx::query(
                "DELETE FROM zuse_rust_slack_zappers \
                 WHERE (team_id, channel_id, route_number) IN ( \
                   SELECT team_id, channel_id, route_number \
                   FROM zuse_rust_slack_zappers \
                   WHERE workspace_id=$1 AND zapper_id=$2 AND account_id=$3 \
                   ORDER BY lower(channel_name), channel_id \
                   LIMIT 1 \
                 )",
            )
            .bind(&q.workspace_id)
            .bind(&q.intern_id)
            .bind(&access.owner_id)
            .execute(&s.pool)
            .await?;
        }
    } else {
        let team = q.team_id.as_deref().ok_or_else(invalid)?;
        let channel = q.channel_id.as_deref().ok_or_else(invalid)?;
        let allowed: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_slack_installs i JOIN zuse_rust_slack_members m USING(team_id) WHERE i.team_id=$1 AND i.scope_owner=$2 AND m.account_id=$2 AND m.actor_id=$3)")
            .bind(team).bind(&access.owner_id).bind(&access.actor.account_id).fetch_one(&s.pool).await?;
        if !allowed {
            return Err(ApiError::forbidden("slack_member_required"));
        }
        let install = s.install(team).await?;
        let info = s
            .api(
                &install.token,
                "conversations.info",
                json!({"channel":channel}),
            )
            .await?;
        let c = &info["channel"];
        if c["is_archived"] == true || c["is_im"] == true || c["is_mpim"] == true {
            return Err(invalid());
        }
        if c["is_member"] != true {
            if c["is_private"] == true {
                return Err(ApiError::forbidden("slack_channel_access_unavailable"));
            }
            s.api(
                &install.token,
                "conversations.join",
                json!({"channel":channel}),
            )
            .await?;
        }
        let channel_name = c["name"].as_str().unwrap_or(channel);
        // Serialize slot assignment, including two simultaneous links into an empty channel.
        let mut tx = s.pool.begin().await?;
        sqlx::query("SELECT team_id FROM zuse_rust_slack_installs WHERE team_id=$1 AND scope_owner=$2 FOR UPDATE")
            .bind(team).bind(&access.owner_id).fetch_one(&mut *tx).await?;
        let inserted = sqlx::query("INSERT INTO zuse_rust_slack_zappers(team_id,channel_id,channel_name,account_id,workspace_id,zapper_id,route_number) SELECT $1,$2,$3,$4,$5,$6,coalesce(max(route_number),0)+1 FROM zuse_rust_slack_zappers WHERE team_id=$1 AND channel_id=$2 ON CONFLICT DO NOTHING")
            .bind(team).bind(channel).bind(channel_name).bind(&access.owner_id).bind(&q.workspace_id).bind(&q.intern_id).execute(&mut *tx).await?.rows_affected();
        tx.commit().await?;
        if inserted == 0 {
            let same: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_slack_zappers WHERE team_id=$1 AND channel_id=$2 AND workspace_id=$3 AND zapper_id=$4 AND account_id=$5)")
                .bind(team).bind(channel).bind(&q.workspace_id).bind(&q.intern_id).bind(&access.owner_id).fetch_one(&s.pool).await?;
            if !same {
                return Err(ApiError::conflict("slack_channel_already_linked"));
            }
        } else {
            crate::intern_chat::wake_channel_joined(
                &s.app,
                &access,
                &q.workspace_id,
                &intern,
                "Slack",
                &format!("#{channel_name}"),
                channel,
                now(),
            )
            .await;
        }
    }
    Ok(Json(s.binding_view(&access, &q).await?))
}

/// Queue the coordinator's answer to a worker report into the most recent
/// Slack conversation that admitted the turn which created that worker. Called before the runtime
/// deletes its report, so a server crash can retry this insert safely.
pub(crate) async fn queue_worker_reply(
    pool: &PgPool,
    master: &MasterKey,
    origin: &crate::runtime::intern_threads::WorkerReportOrigin,
) -> Result<(), ApiError> {
    let ready: bool = crate::db::schema::present(
        pool,
        "SELECT to_regclass('zuse_rust_slack_zappers') IS NOT NULL",
    )
    .await?;
    if !ready {
        return Ok(());
    }
    let rows = sqlx::query("SELECT b.team_id,j.event_id,j.payload FROM zuse_rust_slack_zappers b JOIN LATERAL (SELECT event_id,payload FROM zuse_rust_slack_jobs WHERE team_id=b.team_id AND channel_id=b.channel_id AND created_at<=$3 ORDER BY created_at DESC LIMIT 128) j ON true WHERE b.workspace_id=$1 AND b.zapper_id=$2")
        .bind(&origin.parent_workspace)
        .bind(&origin.intern_id)
        .bind(origin.thread_created_at)
        .fetch_all(pool)
        .await?;
    for row in rows {
        let team: String = row.get("team_id");
        let original: String = row.get("event_id");
        let bytes = master
            .open(
                job_context(&team, &original).as_bytes(),
                &row.get::<String, _>("payload"),
            )
            .map_err(|_| unavailable())?;
        let mut event: Event = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
        let expected = event.result_message.clone().unwrap_or_else(|| {
            format!(
                "cloud-slack-{}-message",
                hash(&format!("{}:{}", event.team, event.id))
            )
        });
        if origin.origin_message != expected {
            continue;
        }
        if event.workspace.as_deref() != Some(&origin.parent_workspace)
            || event.intern.as_deref() != Some(&origin.intern_id)
        {
            continue;
        }
        event.id = format!(
            "zapper-update-{}",
            hash(&format!("{}:{}", origin.child_workspace, origin.report_id))
        );
        event.ts = event.id.clone();
        event.session = Some(origin.coordinator_chat.clone());
        event.progress_ts = None;
        event.replacement_for = None;
        event.result = None;
        event.result_message = Some(origin.reply_message.clone());
        // A worker update has no Slack message of its own to react to.
        event.acknowledged = false;
        event.status_at = None;
        event.succeeded = false;
        event.asked = None;
        let payload = master
            .seal(
                job_context(&team, &event.id).as_bytes(),
                &serde_json::to_vec(&event).map_err(|_| unavailable())?,
            )
            .map_err(|_| unavailable())?;
        sqlx::query("INSERT INTO zuse_rust_slack_jobs(team_id,event_id,payload,next_at,created_at,channel_id,message_ts,thread_ts,phase) VALUES($1,$2,$3,$4,$4,$5,$6,$7,'poll') ON CONFLICT DO NOTHING")
            .bind(&team).bind(&event.id).bind(payload).bind(origin.now).bind(&event.channel).bind(&event.ts).bind(&event.thread).execute(pool).await?;
    }
    Ok(())
}

/// At most this many between-people replies ride with a request…
const BETWEEN_LIMIT: usize = 20;
/// …within this many bytes. The request itself (up to Slack's 40,000
/// characters) rides on top, inside a task command's 128 KiB text bound.
const BETWEEN_BYTES: usize = 24_000;
