//! Server-owned channel bindings and coordinator delivery. No engine inbox polling.
use super::*;
use axum::{
    Json,
    extract::{Query, State},
    http::HeaderMap,
};
use sqlx::Row;
use zuse_protocol::{
    slack::{ChatLink, Persona},
    zappers::Zapper,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Binding {
    workspace_id: String,
    zapper_id: String,
    team_id: Option<String>,
    channel_id: Option<String>,
    remove: Option<bool>,
}
/// Who a Zapper's messages are posted as.
pub(super) fn persona(zapper: &Zapper) -> Persona {
    Persona {
        name: zapper.config.name.chars().take(80).collect(),
        avatar: Some(zapper.config.avatar.clone().unwrap_or_else(|| {
            zuse_protocol::presentation::zapper_mascots::default_avatar(&zapper.id)
        })),
    }
}
impl Slack {
    pub(super) async fn cloud_zapper(
        &self,
        access: &Access,
        workspace: &str,
        zapper: &str,
    ) -> Result<Zapper, ApiError> {
        self.app
            .runtime
            .as_ref()
            .ok_or_else(unavailable)?
            .workspace_zappers(workspace, access)
            .await?
            .into_iter()
            .find(|s| s.zapper.id == zapper)
            .map(|s| s.zapper)
            .ok_or_else(|| ApiError::not_found("cloud_zapper_not_found"))
    }
    /// Linking a Zapper's channel changes what runs under its owner's
    /// accounts: only someone who may manage the Zapper does it.
    async fn require_zapper_manager(
        &self,
        access: &Access,
        workspace: &str,
    ) -> Result<(), ApiError> {
        let row: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1 AND account_id=$2",
        )
        .bind(workspace)
        .bind(&access.owner_id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("cloud_workspace_not_found"))?;
        crate::access::WorkspaceChat::from_row(&row)?
            .authorize(access, crate::access::ChatOperation::ManageZapper)
            .map_err(|_| ApiError::forbidden("zapper_owner_required"))
    }
    async fn binding_view(&self, access: &Access, q: &Binding) -> Result<Value, ApiError> {
        self.cloud_zapper(access, &q.workspace_id, &q.zapper_id)
            .await?;
        let row = sqlx::query("SELECT z.team_id,i.team_name,z.channel_id,z.channel_name FROM zuse_rust_slack_zappers z JOIN zuse_rust_slack_installs i USING(team_id) WHERE z.workspace_id=$1 AND z.zapper_id=$2 AND z.account_id=$3")
            .bind(&q.workspace_id).bind(&q.zapper_id).bind(&access.owner_id).fetch_optional(&self.pool).await?;
        let link = row.map(|r| ChatLink {
            team_id: r.get("team_id"),
            team_name: r.get("team_name"),
            channel_id: r.get("channel_id"),
            channel_name: r.get("channel_name"),
            thread_ts: String::new(),
            sync: true,
            permalink: None,
        });
        let connected: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_slack_members WHERE account_id=$1 AND actor_id=$2)")
            .bind(&access.owner_id).bind(&access.actor.account_id).fetch_one(&self.pool).await?;
        let can_manage = self
            .require_zapper_manager(access, &q.workspace_id)
            .await
            .is_ok();
        Ok(json!({"link":link,"connected":connected,"canManage":can_manage}))
    }
    /// Only mentions and replies in threads already owned by this Zapper route here.
    pub(super) async fn zapper_event(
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
        let row = sqlx::query("SELECT z.workspace_id,z.zapper_id FROM zuse_rust_slack_zappers z WHERE z.team_id=$1 AND z.channel_id=$2 AND ($3 OR EXISTS(SELECT 1 FROM zuse_rust_slack_threads t WHERE t.team_id=z.team_id AND t.channel_id=z.channel_id AND t.thread_ts=$4 AND t.workspace_id=z.workspace_id AND t.zapper_id=z.zapper_id))")
            .bind(&event.team).bind(&event.channel).bind(body["event"]["type"] == "app_mention").bind(&event.thread).fetch_optional(&self.pool).await?;
        if let Some(row) = row {
            event.workspace = Some(row.get("workspace_id"));
            event.zapper = Some(row.get("zapper_id"));
            return Ok(Some(event));
        }
        Ok(None)
    }
    pub(super) async fn process_zapper(
        &self,
        e: &mut Event,
        access: &Access,
        token: &str,
        phase: &str,
    ) -> Result<(), ApiError> {
        use zuse_protocol::cloud_task_commands as wire;
        let workspace = e.workspace.clone().ok_or_else(unavailable)?;
        let zapper_id = e.zapper.clone().ok_or_else(unavailable)?;
        // Recheck the binding and current computer access before every delivery.
        let bound: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_slack_zappers WHERE team_id=$1 AND channel_id=$2 AND workspace_id=$3 AND zapper_id=$4 AND account_id=$5)")
            .bind(&e.team).bind(&e.channel).bind(&workspace).bind(&zapper_id).bind(&access.owner_id).fetch_one(&self.pool).await?;
        if !bound {
            return self.save(e, "done", 0).await;
        }
        // The sender is a mapped member here: a refusal is never fixed by
        // connecting Slack again, so it never asks for that.
        let zapper = match self.cloud_zapper(access, &workspace, &zapper_id).await {
            Ok(z) => z,
            Err(error) if error.status.is_client_error() => {
                self.progress(e, token, refusal(&error)).await?;
                return self.save(e, "done", 0).await;
            }
            Err(error) => return Err(error),
        };
        e.persona = Some(persona(&zapper));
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
        if e.too_large || e.unsupported_files {
            e.result = Some("Send a shorter text request without attachments.".into());
            return self.save(e, "finish", 0).await;
        }
        if phase == "queued" {
            if e.text.trim().is_empty() {
                e.result = Some("Mention Zuse with a request.".into());
                return self.save(e, "finish", 0).await;
            }
            // While the coordinator waits on a question, a reply in a thread
            // it is working in answers it instead of queueing behind it.
            let working: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_slack_threads WHERE team_id=$1 AND channel_id=$2 AND thread_ts=$3 AND workspace_id=$4 AND zapper_id=$5)")
                .bind(&e.team).bind(&e.channel).bind(&e.thread).bind(&workspace).bind(&zapper_id).fetch_one(&self.pool).await?;
            let mut pending = if working {
                self.pending_question(access, &workspace, &zapper.coordinator_chat_id)
                    .await
            } else {
                None
            };
            // The coordinator serves the whole channel: answer only a
            // question its turn for a request in this thread asked.
            if let Some(turn) = pending.as_ref().and_then(|p| p.turn.clone()) {
                let events: Vec<String> = sqlx::query_scalar("SELECT event_id FROM zuse_rust_slack_jobs WHERE team_id=$1 AND channel_id=$2 AND thread_ts=$3 AND event_id<>$4")
                    .bind(&e.team).bind(&e.channel).bind(&e.thread).bind(&e.id).fetch_all(&self.pool).await?;
                if !events.iter().any(|event| {
                    turn == format!(
                        "cloud-slack-{}-message",
                        hash(&format!("{}:{event}", e.team))
                    )
                }) {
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
                    &zapper.coordinator_chat_id,
                    &command,
                    pending,
                    &e.text,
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
            let channel_name: Option<String> = sqlx::query_scalar("SELECT channel_name FROM zuse_rust_slack_zappers WHERE team_id=$1 AND channel_id=$2")
                .bind(&e.team).bind(&e.channel).fetch_optional(&self.pool).await?;
            e.text = zuse_protocol::slack::ZapperRequest {
                author: &author,
                team: &e.team,
                channel: &e.channel,
                // Linking stores the id when Slack gives no name.
                channel_name: channel_name.as_deref().filter(|name| *name != e.channel),
                thread: &e.thread,
                text: &e.text,
            }
            .prompt();
            e.session = Some(zapper.coordinator_chat_id);
            let conflicting: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_slack_threads WHERE team_id=$1 AND channel_id=$2 AND thread_ts=$3 AND (workspace_id IS DISTINCT FROM $4 OR zapper_id IS DISTINCT FROM $5))")
                .bind(&e.team).bind(&e.channel).bind(&e.thread).bind(&workspace).bind(&zapper_id).fetch_one(&self.pool).await?;
            if conflicting {
                e.result = Some("Mention Zuse in a new thread to talk to this Zapper.".into());
                return self.save(e, "finish", 0).await;
            }
            sqlx::query("INSERT INTO zuse_rust_slack_threads(team_id,channel_id,thread_ts,account_id,actor_id,workspace_id,session_id,zapper_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT DO NOTHING")
                .bind(&e.team).bind(&e.channel).bind(&e.thread).bind(&access.owner_id).bind(&access.actor.account_id).bind(&workspace).bind(&e.session).bind(&zapper_id).execute(&self.pool).await?;
            return self.save(e, "enqueue", 0).await;
        }
        let command = format!("cloud-slack-{}", hash(&format!("{}:{}", e.team, e.id)));
        let message = e
            .result_message
            .clone()
            .unwrap_or_else(|| format!("{command}-message"));
        let runtime = self.app.runtime.as_ref().ok_or_else(unavailable)?;
        if phase == "enqueue" {
            let request = wire::Request {
                command_id: command.clone(),
                session_id: e.session.clone().ok_or_else(unavailable)?,
                wake: wire::WakePolicy::ExplicitResume,
                action: wire::Action::Queue {
                    queue_id: command.clone(),
                    message_id: message,
                    input: wire::Input {
                        run_selection: None,
                        text: e.text.clone(),
                        attachments: vec![],
                        computer_files: vec![],
                        file_refs: vec![],
                        skill_refs: vec![],
                        annotations: vec![],
                        as_goal: false,
                    },
                    hold_for_turn_end: false,
                },
            };
            runtime
                .task_command_submit(&workspace, access, request, now())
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
        if super::worker::task_failed(&status) {
            e.result =
                Some("The task could not finish. Open Zuse to inspect it before retrying.".into());
            return self.save(e, "finish", 0).await;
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
}
/// Asked of a Slack user we cannot map to a Zuse account.
pub(super) const CONNECT: &str = "Connect your Slack account from Zuse → Settings → Cloud → Slack so this Zapper knows you're on its team, then send this request again.";
/// Told to a mapped member a Zapper refuses. Every member of a team may talk
/// to its Zappers, so this is someone outside it or a Zapper that is gone.
pub(super) fn refusal(error: &ApiError) -> &'static str {
    if error.status == axum::http::StatusCode::NOT_FOUND {
        "This Zapper is no longer available. Link this channel to a Zapper again from Zuse."
    } else {
        "Only members of the Zuse workspace that owns this Zapper can message it."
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
    s.cloud_zapper(&access, &q.workspace_id, &q.zapper_id)
        .await?;
    s.require_zapper_manager(&access, &q.workspace_id).await?;
    if q.remove == Some(true) {
        sqlx::query("DELETE FROM zuse_rust_slack_zappers WHERE workspace_id=$1 AND zapper_id=$2 AND account_id=$3")
            .bind(&q.workspace_id).bind(&q.zapper_id).bind(&access.owner_id).execute(&s.pool).await?;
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
        let inserted = sqlx::query("INSERT INTO zuse_rust_slack_zappers(team_id,channel_id,channel_name,account_id,workspace_id,zapper_id) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING")
            .bind(team).bind(channel).bind(c["name"].as_str().unwrap_or(channel)).bind(&access.owner_id).bind(&q.workspace_id).bind(&q.zapper_id).execute(&s.pool).await?.rows_affected();
        if inserted == 0 {
            let same: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_slack_zappers WHERE team_id=$1 AND channel_id=$2 AND workspace_id=$3 AND zapper_id=$4 AND account_id=$5)")
                .bind(team).bind(channel).bind(&q.workspace_id).bind(&q.zapper_id).bind(&access.owner_id).fetch_one(&s.pool).await?;
            if !same {
                return Err(ApiError::conflict("slack_channel_already_linked"));
            }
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
    child: &str,
    report: &str,
    message: &str,
    now: i64,
) -> Result<(), ApiError> {
    let ready: bool =
        sqlx::query_scalar("SELECT to_regclass('zuse_rust_slack_zappers') IS NOT NULL")
            .fetch_one(pool)
            .await?;
    if !ready {
        return Ok(());
    }
    let rows = sqlx::query("SELECT b.team_id,b.channel_id,t.parent_workspace,t.coordinator_chat,t.zapper_id,t.name,e.message_id AS origin_message,j.event_id,j.payload FROM zuse_rust_zapper_threads t JOIN zuse_rust_slack_zappers b ON b.workspace_id=t.parent_workspace AND b.zapper_id=t.zapper_id JOIN LATERAL (SELECT message_id FROM zuse_rust_task_command_execution WHERE workspace_id=t.parent_workspace AND session_id=t.coordinator_chat AND message_id IS NOT NULL AND created_at<=t.created_at ORDER BY created_at DESC LIMIT 1) e ON true JOIN LATERAL (SELECT event_id,payload FROM zuse_rust_slack_jobs WHERE team_id=b.team_id AND channel_id=b.channel_id AND created_at<=t.created_at ORDER BY created_at DESC LIMIT 128) j ON true WHERE t.child_workspace=$1")
        .bind(child).fetch_all(pool).await?;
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
        let origin: Option<String> = row.get("origin_message");
        let expected = event.result_message.clone().unwrap_or_else(|| {
            format!(
                "cloud-slack-{}-message",
                hash(&format!("{}:{}", event.team, event.id))
            )
        });
        if origin.as_deref() != Some(&expected) {
            continue;
        }
        let workspace: String = row.get("parent_workspace");
        let zapper: String = row.get("zapper_id");
        if event.workspace.as_deref() != Some(&workspace)
            || event.zapper.as_deref() != Some(&zapper)
        {
            continue;
        }
        event.id = format!("zapper-update-{}", hash(&format!("{child}:{report}")));
        event.ts = event.id.clone();
        event.session = Some(row.get("coordinator_chat"));
        event.progress_ts = None;
        event.replacement_for = None;
        event.result = None;
        event.result_message = Some(message.to_owned());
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
            .bind(&team).bind(&event.id).bind(payload).bind(now).bind(&event.channel).bind(&event.ts).bind(&event.thread).execute(pool).await?;
    }
    Ok(())
}
