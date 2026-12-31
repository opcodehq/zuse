//! Shared coordinator turn delivery, projection polling, question answering,
//! refusal copy, and mascot avatar rendering for external chat adapters (Slack, Discord).
pub(crate) mod avatars;
pub(crate) mod questions;

use crate::runtime::messages::{NewMessage, Origin};
use crate::{access::Access, error::ApiError, routes::AppState};
use serde_json::Value;
use zuse_protocol::{
    chat_bridges::MessageSource, cloud_task_commands as wire, interns::Intern,
    session_commands::SessionCommandPayload,
};

pub(crate) const ACCESS_CHANGED: &str = "Your Zuse access to this workspace changed, so this request didn't run. Ask a workspace admin to restore it, then send it again.";
pub(crate) const TRY_AGAIN: &str = "Zuse couldn't start this task. Try again in a moment.";

fn unavailable() -> ApiError {
    ApiError::unavailable("zapper_chat_unavailable")
}

/// Look up one cloud Intern visible to `access` on `workspace`.
pub(crate) async fn cloud_intern(
    app: &AppState,
    access: &Access,
    workspace: &str,
    intern: &str,
) -> Result<Intern, ApiError> {
    app.runtime
        .as_ref()
        .ok_or_else(unavailable)?
        .workspace_interns(workspace, access)
        .await?
        .into_iter()
        .find(|s| s.intern.id == intern)
        .map(|s| s.intern)
        .ok_or_else(|| ApiError::not_found("cloud_zapper_not_found"))
}

/// Verify workspace billing and team-computer sender admission before creating
/// any thread or queuing work.
pub(crate) async fn admit_sender(
    app: &AppState,
    access: &Access,
    workspace: Option<&str>,
    now: i64,
) -> Result<(), ApiError> {
    app.runtime
        .as_ref()
        .ok_or_else(unavailable)?
        .admit_slack_sender(access, workspace, now)
        .await
}

/// Queue a new turn on an Intern's coordinator chat.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn queue_turn(
    app: &AppState,
    access: &Access,
    workspace: &str,
    session: &str,
    command: &str,
    message: &str,
    text: String,
    source: Option<MessageSource>,
    now: i64,
) -> Result<(), ApiError> {
    app.runtime
        .as_ref()
        .ok_or_else(unavailable)?
        .accept_message(
            workspace,
            access,
            NewMessage {
                session: session.to_owned(),
                command: command.to_owned(),
                id: message.to_owned(),
                input: wire::Input {
                    source,
                    ..wire::Input::text(text)
                },
                origin: Origin::Chat,
            },
            now,
        )
        .await?;
    Ok(())
}

/// Wake an Intern immediately when it is added to a Slack channel or Discord
/// server so it reads recent context, ensures its 60-minute auto-wake is on,
/// and posts a brief, value-adding greeting tailored to its job.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn wake_channel_joined(
    app: &AppState,
    access: &Access,
    workspace: &str,
    intern: &Intern,
    platform: &str,
    place_name: &str,
    place_id: &str,
    now: i64,
) {
    let tool = if platform == "Discord" {
        "zapper_discord"
    } else {
        "zapper_slack"
    };
    let text = format!(
        "You were just added to {platform} ({place_name}, id: {place_id}).\n\n\
         1. Read the recent messages there using `{tool}` (and inspect your linked repositories/GitHub status if relevant to your job).\n\
         2. Make sure you have an active hourly check-in automation via `zapper_automation` (`cron: \"0 * * * *\"`, `onlyWhenNew: true`) if you don't already have one.\n\
         3. Post a short, natural greeting to {platform} using `{tool}` `post` that immediately adds value based on what people are actually discussing or working on right now, through the lens of your purpose and INSTRUCTIONS.md. Keep it concise and concrete — never a generic \"Hi, I'm a bot\" message. If the channel is completely empty, a one-line hello naming what you're here to help with is enough."
    );
    // Deterministic IDs make retries idempotent for the same channel binding.
    let command = format!("channel-joined-{platform}-{place_id}");
    let message = format!("zapper-join-{platform}-{place_id}");
    // Mark as an unprompted system wake (`typed: false`) so `post_turn` enforces
    // the unanswered-post hold on Slack and Discord.
    let source = Some(MessageSource::Intern {
        text: text.clone(),
        sender: zuse_protocol::presentation::intern_message::InternSender {
            intern_id: intern.id.clone(),
            chat_id: intern.coordinator_chat_id.clone(),
            name: intern.config.name.clone(),
            avatar: intern.config.avatar.clone(),
            activity: true,
            person: None,
        },
        typed: false,
    });
    if let Err(error) = queue_turn(
        app,
        access,
        workspace,
        &intern.coordinator_chat_id,
        &command,
        &message,
        text,
        source,
        now,
    )
    .await
    {
        tracing::warn!(
            workspace = %workspace,
            intern = %intern.id,
            platform,
            place_id,
            code = error.code,
            "channel-joined wake skipped"
        );
    }
}

/// Answer an agent's pending input question with a thread reply. `note` is
/// ours, not the person's: it never decides which option they picked.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn answer_question(
    app: &AppState,
    access: &Access,
    workspace: &str,
    session: &str,
    command: &str,
    message: &str,
    pending: questions::Pending,
    reply: &str,
    note: &str,
    now: i64,
) -> Result<(), ApiError> {
    let answers = questions::answers(&pending.questions, reply);
    let answers = questions::noted(&pending.questions, answers, note);
    respond(
        app, access, workspace, session, command, message, pending, answers, now,
    )
    .await
}

/// Close an agent's question without an answer, as the apps' Dismiss does.
/// The command is named by the question, so it is closed once however many
/// messages ask for it.
pub(crate) async fn dismiss_question(
    app: &AppState,
    access: &Access,
    workspace: &str,
    session: &str,
    pending: questions::Pending,
    now: i64,
) -> Result<(), ApiError> {
    let command = questions::dismissal(session, &pending.request_id);
    let message = format!("{command}-message");
    respond(
        app,
        access,
        workspace,
        session,
        &command,
        &message,
        pending,
        vec![],
        now,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn respond(
    app: &AppState,
    access: &Access,
    workspace: &str,
    session: &str,
    command: &str,
    message: &str,
    pending: questions::Pending,
    answers: Vec<zuse_protocol::UserInputAnswer>,
    now: i64,
) -> Result<(), ApiError> {
    let request = wire::Request {
        command_id: command.to_owned(),
        session_id: session.to_owned(),
        wake: wire::WakePolicy::PreserveSleep,
        action: wire::Action::Submit {
            message_id: message.to_owned(),
            payload: SessionCommandPayload::RespondInput {
                answers,
                request_id: pending.request_id,
            },
            attachments: vec![],
            based_on: None,
        },
    };
    app.runtime
        .as_ref()
        .ok_or_else(unavailable)?
        .task_command_submit(workspace, access, request, now)
        .await?;
    Ok(())
}

/// The newest saved projection of a chat, if its cloud computer published one.
/// Reading saved projections never wakes compute.
pub(crate) async fn read_head(
    store: &crate::store::Store,
    access: &Access,
    workspace: &str,
    session: &str,
) -> Result<Option<zuse_cloud_projection::Head>, ApiError> {
    let query = crate::transcript::ReadQuery {
        format: Some(zuse_cloud_projection::FORMAT.into()),
        ..Default::default()
    };
    let read = store
        .transcript_read(access, workspace, session, query, false)
        .await?;
    let checkpoint = &read["checkpoint"];
    if checkpoint.is_null() {
        return Ok(None);
    }
    let cursor = serde_json::from_value(checkpoint["metadata"]["cursor"].clone())
        .map_err(|_| unavailable())?;
    let key = zuse_cloud_projection::TranscriptKey::parse(
        checkpoint["transcriptKey"]
            .as_str()
            .ok_or_else(unavailable)?,
    )
    .map_err(|_| unavailable())?;
    let head: zuse_cloud_projection::Head = key
        .open(
            workspace,
            session,
            &cursor,
            None,
            checkpoint["ciphertext"].as_str().ok_or_else(unavailable)?,
        )
        .map_err(|_| unavailable())?;
    if head.schema_version != 1
        || head.payload_format != zuse_cloud_projection::FORMAT
        || head.chat.id != session
        || Some(head.runtime_generation) != checkpoint["metadata"]["runtimeGeneration"].as_i64()
        || head.workspace_id != workspace
        || head.session_id != session
        || head.cursor != cursor
    {
        return Err(unavailable());
    }
    Ok(Some(head))
}

/// Extract the finished reply and success flag for `message` from a projection head.
pub(crate) fn turn_result(
    head: &zuse_cloud_projection::Head,
    message: &str,
) -> Option<(String, bool)> {
    let result = head.slack_results.get(message)?;
    let suffix = match result.status {
        zuse_protocol::DoneStatus::Completed => "",
        zuse_protocol::DoneStatus::Errored => {
            "\n\nThe agent reported an error. Open Zuse for details."
        }
        zuse_protocol::DoneStatus::Interrupted => "\n\nThe task was interrupted.",
    };
    Some((
        zuse_protocol::chat_bridges::result_text(&result.text) + suffix,
        matches!(result.status, zuse_protocol::DoneStatus::Completed),
    ))
}

/// A task command that will not produce the request's result.
pub(crate) fn task_failed(status: &Value) -> bool {
    matches!(
        status["executionState"].as_str(),
        Some("failed" | "cancelled" | "outcome-unknown")
    ) || matches!(
        status["deliveryState"].as_str(),
        Some("rejected" | "expired" | "cancelled")
    )
}

/// How a request's task command stands, for a chat that posts its result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TaskEnd {
    /// Still on its way, or finished with a result to read.
    Going,
    /// It will not produce the result; tell the member this, in plain words.
    Failed(&'static str),
}

/// Told when the computer was lost under a request and the server did not, or
/// no longer, run it again.
pub(crate) const INTERRUPTED: &str = "Your cloud computer restarted while working on this. Open the chat in Zuse to continue, or send the request again.";
/// Told when someone stopped the request in Zuse.
pub(crate) const STOPPED: &str = "This request was stopped in Zuse.";
/// Told when the agent's own sign-in was refused.
pub(crate) const AGENT_SIGN_IN: &str =
    "The agent's sign-in was refused or has expired. Reconnect it in Zuse, then send this again.";
/// Told for any other end without a result.
pub(crate) const STOPPED_EARLY: &str = "The agent stopped before finishing this request. Open the chat in Zuse to see what happened, then send it again.";

/// The computer, not a person or the agent, ended this turn: an interrupted
/// turn nobody stopped (`turn-interrupted`, which a restart or a wake under
/// a running turn reports), or one the server or the runtime's restart
/// recovery marked lost (`RuntimeLost`).
pub(crate) fn interrupted_by_computer(status: &Value, stopped_by_person: bool) -> bool {
    use zuse_protocol::failure_class::FailureClass;
    let code = status["errorCode"].as_str();
    match status["executionState"].as_str() {
        Some("cancelled") => code == Some("turn-interrupted") && !stopped_by_person,
        Some("failed" | "outcome-unknown") => {
            FailureClass::from_error_code(code) == Some(FailureClass::RuntimeLost)
        }
        _ => false,
    }
}

/// Where a request's task command stands, by its status and whether a person
/// sent a stop for its chat since it was admitted. Plain words by cause
/// (SLACK-18): interrupted by the computer, access, anything else. A chat
/// never sends a request again: the server runs a lost turn again itself, and
/// while it does the status is not a failure.
pub(crate) fn task_end(status: &Value, stopped_by_person: bool) -> TaskEnd {
    use zuse_protocol::failure_class::FailureClass;
    if !task_failed(status) {
        return TaskEnd::Going;
    }
    if interrupted_by_computer(status, stopped_by_person) {
        return TaskEnd::Failed(INTERRUPTED);
    }
    let code = status["errorCode"].as_str();
    if status["deliveryCategory"].as_str() == Some(crate::runtime::mailbox::SENDER_REVOKED) {
        return TaskEnd::Failed(ACCESS_CHANGED);
    }
    TaskEnd::Failed(match (status["executionState"].as_str(), code) {
        (Some("cancelled"), _) => STOPPED,
        _ if FailureClass::from_error_code(code) == Some(FailureClass::Stopped) => STOPPED,
        _ if FailureClass::from_error_code(code) == Some(FailureClass::AuthFailed) => AGENT_SIGN_IN,
        _ if FailureClass::from_error_code(code) == Some(FailureClass::ModelCapacity) => {
            "The model's provider was busy, so this request didn't finish. Send it again in a minute."
        }
        _ if FailureClass::from_error_code(code) == Some(FailureClass::CliModelUnsupported) => {
            "The agent on this computer can't run the chosen model. Pick another model in Zuse, then send this again."
        }
        _ if FailureClass::from_error_code(code) == Some(FailureClass::UnsupportedInput) => {
            "This model can't take part of this request (an image, tools or that reasoning level). Pick another model in Zuse, then send this again."
        }
        // Never ran: refused or expired before the computer took it.
        (None | Some("queued"), _) => TRY_AGAIN,
        _ => STOPPED_EARLY,
    })
}

/// Whether a person sent a stop to chat `session` on `workspace` at or after
/// `since` (ms): such an interrupted turn is theirs, never retried.
pub(crate) async fn stopped_by_person(
    pool: &sqlx::PgPool,
    workspace: &str,
    session: &str,
    since: i64,
) -> Result<bool, ApiError> {
    Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND envelope->>'sessionId'=$2 AND envelope->>'kind'='zuse.session.interrupt' AND accepted_at>=$3)")
        .bind(workspace).bind(session).bind(since).fetch_one(pool).await?)
}

/// What a chat member reads when a request is refused: what's wrong and what
/// to do, never an internal code.
pub(crate) fn refusal_text(code: &str) -> String {
    use zuse_protocol::cloud_launch::{Purpose, Refusal};
    if let Some(refusal) = Refusal::from_code(code) {
        return refusal.message(Purpose::Slack);
    }
    match code {
        crate::runtime::mailbox::SENDER_REVOKED
        | "organization_access_denied"
        | "organization_access_revoked"
        | "organization_workspaces_disabled"
        | "workspace_access_denied"
        | "slack_workspace_access_denied"
        | "discord_workspace_access_denied" => ACCESS_CHANGED,
        zuse_protocol::workspace_account::WORKSPACE_PLAN_REQUIRED => {
            "This Zuse workspace needs a plan to run tasks. Ask a workspace admin to choose one in Zuse settings, then send this again."
        }
        "slack_project_not_ready" => {
            "Your Slack repository isn't ready. Choose one in Zuse → Settings → Cloud → Slack, then send this again."
        }
        // The words the apps use for it.
        "server_command_admission_update_required" => {
            "This chat was started before Cloud messaging was enabled for its computer. Start a new thread to continue."
        }
        "slack_request_too_large" | "slack_thread_context_too_large" => {
            "This request is too long. Shorten it, or continue in Zuse."
        }
        _ => TRY_AGAIN,
    }
    .into()
}
