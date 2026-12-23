//! Explicit API-owned commands. Legacy guest RPC is never a fallback for a v2 task.
use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use zuse_protocol::{
    cloud_assets::Asset, cloud_task_commands as wire, methods,
    session_commands::SessionCommandPayload,
};
pub(super) mod assets;

type ModeKey = (String, Option<String>, String);
#[derive(Default)]
pub(super) struct Manager {
    uploads: assets::Manager,
    modes: std::sync::Mutex<std::collections::HashMap<ModeKey, (Mode, i64)>>,
}
/// What a computer's server metadata says about its commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mode {
    v2: bool,
    /// Most files one message may carry on this server.
    attachment_limit: usize,
}
impl Mode {
    fn from_metadata(metadata: &Value) -> Self {
        Self {
            v2: metadata["commandDeliveryMode"] == wire::MODE
                && metadata["commandAdmissionVersion"] == wire::VERSION,
            attachment_limit: zuse_protocol::cloud_assets::advertised_limit(
                &metadata[zuse_protocol::cloud_assets::MESSAGE_LIMIT_FIELD],
            ),
        }
    }
}
impl Manager {
    pub(super) fn hosted() -> Self {
        Self {
            uploads: assets::Manager::hosted(),
            modes: Default::default(),
        }
    }

    fn cached(&self, key: &ModeKey) -> Option<Mode> {
        self.modes
            .lock()
            .ok()?
            .get(key)
            .filter(|(_, at)| *at > chrono::Utc::now().timestamp_millis() - 10_000)
            .map(|(mode, _)| *mode)
    }
    fn remember(&self, key: ModeKey, mode: Mode) {
        if let Ok(mut rows) = self.modes.lock() {
            let now = chrono::Utc::now().timestamp_millis();
            rows.retain(|k, (_, at)| k.0 == key.0 && k.1 == key.1 && *at > now - 10_000);
            if rows.len() < 512 || rows.contains_key(&key) {
                rows.insert(key, (mode, now));
            }
        }
    }
}
/// How many files a cloud action carries; zero for actions without any.
fn action_files(action: &wire::Action) -> usize {
    match action {
        wire::Action::Submit {
            attachments,
            payload,
            ..
        } => {
            attachments.len()
                + match payload {
                    SessionCommandPayload::Run { request, .. } => request.attachments.len(),
                    _ => 0,
                }
        }
        _ => 0,
    }
}

pub const ASSET_PREFIX: &str = "cloud-asset://";
pub fn asset_ref(asset: &Asset) -> Result<String> {
    let encoded = URL_SAFE_NO_PAD.encode(serde_json::to_vec(asset)?);
    ensure!(encoded.len() <= 4096, "Invalid cloud attachment metadata.");
    Ok(format!(
        "{ASSET_PREFIX}{encoded}/{}",
        asset.original_name.replace(['/', '\\'], "_")
    ))
}
pub fn parse_asset_ref(path: &str) -> Result<Asset> {
    let encoded = path
        .strip_prefix(ASSET_PREFIX)
        .and_then(|v| v.split('/').next())
        .filter(|v| !v.is_empty() && v.len() <= 4096)
        .ok_or_else(|| {
            anyhow::anyhow!("Upload this attachment to the selected cloud computer first.")
        })?;
    let asset: Asset = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(encoded)?)?;
    ensure!(
        !asset.asset_id.is_empty()
            && asset.size_bytes <= zuse_protocol::cloud_assets::MAX_BYTES
            && asset.original_name.len() <= 512
            && zuse_protocol::cloud_assets::supported_mime(&asset.mime_type),
        "Invalid cloud attachment metadata."
    );
    Ok(asset)
}
fn paths(value: &Value) -> Result<Vec<Asset>> {
    let rows = value
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Cloud attachments are unavailable."))?;
    ensure!(
        rows.len() <= zuse_protocol::cloud_assets::MAX_ASSETS,
        "{}",
        zuse_protocol::cloud_assets::too_many_message(zuse_protocol::cloud_assets::MAX_ASSETS)
    );
    rows.iter()
        .map(|v| {
            parse_asset_ref(
                v.as_str()
                    .ok_or_else(|| anyhow::anyhow!("Invalid cloud attachment."))?,
            )
        })
        .collect()
}
fn string(p: &Value, key: &str) -> Result<String> {
    Ok(p[key]
        .as_str()
        .filter(|v| !v.is_empty() && v.len() <= 512)
        .ok_or_else(|| anyhow::anyhow!("Cloud command is missing {key}."))?
        .to_owned())
}
/// The admission query a `CloudTaskCommand` carries: a caller that shows
/// server-queued messages asks for a run that has to wait for its computer to
/// be queued instead of refused ([`QUEUE_WHILE_WAITING`]). Servers without it
/// ignore the flag and refuse as before.
///
/// [`QUEUE_WHILE_WAITING`]: zuse_protocol::cloud_runtime_updates::QUEUE_WHILE_WAITING
pub(super) fn submit_query(params: &Value) -> Vec<(String, String)> {
    use zuse_protocol::cloud_runtime_updates::QUEUE_WHILE_WAITING;
    if params[QUEUE_WHILE_WAITING] == true {
        vec![(QUEUE_WHILE_WAITING.into(), "true".into())]
    } else {
        Vec::new()
    }
}
/// Whether `path` has the shape of a file uploaded to a cloud computer
/// (`<data>/uploads/<id>-<name>`). The computer itself checks it is one of its
/// own uploads before a run reads it.
fn computer_upload_path(path: &str) -> bool {
    let path = std::path::Path::new(path);
    path.is_absolute()
        && path.as_os_str().len() <= 1024
        && path.components().all(|part| {
            matches!(
                part,
                std::path::Component::RootDir | std::path::Component::Normal(_)
            )
        })
        && path
            .parent()
            .and_then(|parent| parent.file_name())
            .is_some_and(|name| name == "uploads")
}
pub(super) fn normalize(name: &str, p: &Value) -> Result<wire::Request> {
    let session_id = string(p, "chatId")?;
    let command_id = p["cloudCommandId"]
        .as_str()
        .or_else(|| p["commandId"].as_str())
        .filter(|v| !v.is_empty() && v.len() <= 128)
        .map(str::to_owned)
        .ok_or_else(|| {
            anyhow::anyhow!("Cloud action identity is missing. Retry the original action.")
        })?;
    let action = match name {
        methods::CREATE_THREAD_SESSION => wire::Action::CreateSession {
            title: p["title"].as_str().map(str::to_owned),
        },
        methods::QUEUE_COMMAND => {
            let mut payload: SessionCommandPayload = serde_json::from_value(p["command"].clone())?;
            let attachments = if let SessionCommandPayload::Run { request, .. } = &mut payload {
                // Files already uploaded straight to the computer stay on the
                // run by their path there; `cloud-asset://` refs are files a
                // server still holds. Any other path (this device's) fails.
                let (computer, held): (Vec<String>, Vec<String>) =
                    std::mem::take(&mut request.attachments)
                        .into_iter()
                        .partition(|path| computer_upload_path(path));
                let assets = paths(&serde_json::to_value(&held)?)?;
                ensure!(
                    assets.len() + computer.len() <= zuse_protocol::cloud_assets::MAX_ASSETS,
                    "{}",
                    zuse_protocol::cloud_assets::too_many_message(
                        zuse_protocol::cloud_assets::MAX_ASSETS
                    )
                );
                // Local cwd, worktree and MCP configuration are never guest authority.
                ensure!(
                    request.worktree.is_none() && request.mcp.is_none() && request.resume.is_none(),
                    "This cloud action requires a task-relative run."
                );
                request.prompt = zuse_protocol::message_attachments::parse(&request.prompt).text;
                // A chat whose folder the computer owns (an Intern's own chat
                // runs in its Intern's folder, set by the computer for every
                // turn) shows that absolute path. Send it as the chat's own
                // folder: refusing it here failed every send in a cloud
                // Intern's chat before it left this device (2026-12-18).
                if std::path::Path::new(&request.cwd).is_absolute() || request.cwd.starts_with('~')
                {
                    tracing::info!(cwd = %request.cwd, "Cloud run sent in the chat's own folder");
                    request.cwd = ".".into();
                }
                ensure!(
                    request.cwd.len() <= 4096
                        && !request.cwd.contains('\\')
                        && !std::path::Path::new(&request.cwd).is_absolute()
                        && std::path::Path::new(&request.cwd)
                            .components()
                            .all(|part| matches!(
                                part,
                                std::path::Component::Normal(_) | std::path::Component::CurDir
                            )),
                    "Choose a task-relative working directory for this cloud command."
                );
                if request.cwd.is_empty() {
                    request.cwd = ".".into();
                }
                request.attachments = computer;
                assets
            } else {
                if let SessionCommandPayload::Steer { prompt, .. } = &payload {
                    ensure!(
                        zuse_protocol::message_attachments::parse(prompt)
                            .attachments
                            .is_empty(),
                        "Use Send now to deliver cloud attachments."
                    );
                }
                Vec::new()
            };
            let message_id = match &payload {
                SessionCommandPayload::Run { message_id, .. } => message_id.clone(),
                SessionCommandPayload::Steer {
                    message_id: Some(id),
                    ..
                } => id.clone(),
                _ => format!("message:{command_id}"),
            };
            wire::Action::Submit {
                message_id,
                payload,
                attachments,
                based_on: serde_json::from_value(p.get("basedOn").cloned().unwrap_or(Value::Null))?,
            }
        }
        _ => anyhow::bail!("Unsupported cloud command action."),
    };
    // Only an explicit foreground Run may request wake. Session creation
    // and steering remain nonwaking even if a caller adds it.
    let wake = if matches!(
        &action,
        wire::Action::Submit {
            payload: SessionCommandPayload::Run { .. },
            ..
        }
    ) {
        serde_json::from_value::<Option<wire::WakePolicy>>(
            p.get("wake").cloned().unwrap_or(Value::Null),
        )?
        .unwrap_or_default()
    } else {
        wire::WakePolicy::PreserveSleep
    };
    Ok(wire::Request {
        command_id,
        session_id,
        action,
        wake,
    })
}
/// A new thread's chat row, from the server's registration of its session.
fn registered_chat(p: &Value, reply: &Value) -> Result<Value> {
    ensure!(
        reply["sessionId"] == p["chatId"]
            && reply["threadId"].as_str().is_some_and(|id| !id.is_empty()),
        "Cloud session response does not match its requested identity."
    );
    let at = reply["createdAt"]
        .as_i64()
        .and_then(chrono::DateTime::<chrono::Utc>::from_timestamp_millis)
        .ok_or_else(|| anyhow::anyhow!("Cloud session timestamp is unavailable."))?;
    let mut chat = p
        .get("templateChat")
        .filter(|c| c.is_object())
        .cloned()
        .unwrap_or(json!({}));
    chat["id"] = reply["sessionId"].clone();
    chat["threadId"] = reply["threadId"].clone();
    chat["createdAt"] = json!(at);
    chat["archived"] = json!(false);
    chat["cwd"] = json!(".");
    chat["title"] = p["title"].clone();
    chat["harnessSessionId"] = Value::Null;
    chat["harnessSessionCwd"] = Value::Null;
    chat["lastMessageAt"] = Value::Null;
    chat["lastMessagePreview"] = Value::Null;
    Ok(chat)
}
/// Controller-only signal after admission. Its consumer owns a passive status
/// subscription; constructing a weak Manager entry here would drop the socket.
pub(super) fn passive_attachment(
    auth: &Auth,
    account: &str,
    organization: Option<&str>,
    workspace: &str,
    request: &wire::Request,
    receipt: &Value,
) -> Result<Option<Value>> {
    scoped(auth, account, organization)?;
    if request.wake != wire::WakePolicy::ExplicitResume
        || !matches!(
            &request.action,
            wire::Action::Submit {
                payload: SessionCommandPayload::Run { .. },
                ..
            }
        )
        || receipt["durablyAdmitted"] != true
        || receipt["commandId"] != request.command_id
    {
        return Ok(None);
    }
    Ok(Some(
        json!({"mode":"passive","accountId":account,"organizationId":organization,
        "workspaceId":workspace,"sessionId":request.session_id,"commandId":request.command_id}),
    ))
}

fn scoped(auth: &Auth, account: &str, organization: Option<&str>) -> Result<()> {
    ensure!(
        auth.user_id().as_deref() == Some(account) && auth.state().org_id() == organization,
        "The cloud account changed. Reopen this computer."
    );
    Ok(())
}
/// Queue verbs a cloud conversation no longer takes: its messages are sent,
/// acted on and read as messages, never through the engine's queue methods.
fn removed(name: &str) -> bool {
    matches!(
        name,
        methods::WATCH_QUEUE
            | methods::QUEUE_MESSAGE
            | methods::UPDATE_QUEUED_MESSAGE
            | methods::BEGIN_QUEUED_MESSAGE_EDIT
            | methods::RENEW_QUEUED_MESSAGE_EDIT
            | methods::FINISH_QUEUED_MESSAGE_EDIT
            | methods::MOVE_QUEUED_MESSAGE
            | methods::REMOVE_QUEUED_MESSAGE
            | methods::SEND_QUEUED_MESSAGE_NOW
            | methods::STEER_QUEUED_MESSAGE_NOW
    )
}
/// Uploads marked for the computer, and reads of a file already there (an
/// absolute path rather than a server `cloud-asset://` ref), go to the
/// computer itself instead of server asset storage.
pub(super) fn computer_file_call(name: &str, p: &Value) -> bool {
    match name {
        methods::UPLOAD_CHUNK | methods::UPLOAD_COMMIT => p["computer"] == true,
        methods::READ_ATTACHMENT_CHUNK => {
            p["path"].as_str().is_some_and(|path| path.starts_with('/'))
        }
        _ => false,
    }
}
/// How a computer's server takes commands, read at most every ten seconds.
async fn mode(
    api: &CloudApi,
    auth: &Auth,
    token: &str,
    account: &str,
    organization: Option<&str>,
    workspace: &str,
) -> Result<Mode> {
    let key = (
        account.to_owned(),
        organization.map(str::to_owned),
        workspace.to_owned(),
    );
    if let Some(mode) = api.task_commands.cached(&key) {
        return Ok(mode);
    }
    let metadata = api
        .request_scoped(
            token,
            &["v1", "cloud", "workspaces", workspace],
            None,
            organization,
            &[],
        )
        .await?;
    scoped(auth, account, organization)?;
    let metadata = metadata.get("workspace").unwrap_or(&metadata);
    let mode = Mode::from_metadata(metadata);
    ensure!(
        mode.v2
            || metadata["commandDeliveryMode"].is_null()
            || metadata["commandDeliveryMode"] == "mailbox-v1",
        "Cloud command mode is unsupported. Reopen this computer."
    );
    api.task_commands.remember(key, mode);
    Ok(mode)
}
/// Called before acquiring an execution environment. A sleeping guest stays asleep.
pub(super) async fn maybe_forward(
    api: Arc<CloudApi>,
    auth: Auth,
    account: String,
    organization: Option<String>,
    workspace: String,
    name: &str,
    p: Value,
    id: u64,
) -> Result<Option<zuse_rpc::RpcReply>, zuse_rpc::RpcError> {
    use futures::StreamExt;
    use zuse_rpc::{RpcError, RpcReply};
    // Files for a run, a queued message or a queued message's edit go straight
    // to the awake computer; the server never stores them, and they read back
    // from the computer. Server-held files of older clients still read back.
    if computer_file_call(name, &p) {
        return Ok(None);
    }
    if methods::spec(name).cloud == methods::CloudServer::Computer {
        return Ok(None);
    }
    if removed(name) {
        return Err(RpcError::Failed(format!(
            "{name} is not supported for a cloud conversation."
        )));
    }
    let cleanup = (
        api.clone(),
        auth.clone(),
        account.clone(),
        organization.clone(),
        workspace.clone(),
    );
    // What a failure is logged with: never the message text or files.
    let chat = p["chatId"]
        .as_str()
        .or_else(|| p["request"]["chatId"].as_str())
        .map(str::to_owned);
    let mut command_id: Option<String> = p["request"]["commandId"]
        .as_str()
        .or_else(|| p["cloudCommandId"].as_str())
        .map(str::to_owned);
    let logged_workspace = workspace.clone();
    let run=async {
        scoped(&auth,&account,organization.as_deref())?;
        let token=auth.access_token().await?;scoped(&auth,&account,organization.as_deref())?;
        let Mode{v2,attachment_limit}=mode(&api,&auth,&token,&account,organization.as_deref(),&workspace).await?;
        if !v2 {
            ensure!(name!=methods::CLOUD_TASK_COMMAND&&p["commandDeliveryMode"]!=wire::MODE&&!p["path"].as_str().is_some_and(|v|v.starts_with(ASSET_PREFIX)),"This computer does not support server-admitted commands. Reopen its current configuration.");
            tracing::info!(
                legacy_path = "mailbox-v1",
                workspace = %workspace,
                method = name,
                "cloud legacy path telemetry"
            );
            return Ok::<_,anyhow::Error>(None);
        }
        if matches!(name,methods::UPLOAD_CHUNK|methods::UPLOAD_COMMIT|methods::READ_ATTACHMENT_CHUNK){
            let reply=assets::forward(&api,&auth,&account,organization.as_deref(),&workspace,name,p).await?;
            return Ok(Some(RpcReply::Stream(futures::stream::once(async move{json!({"id":id,"ok":reply})}).boxed())));
        }
        let request=if name==methods::CLOUD_TASK_COMMAND {serde_json::from_value::<wire::Request>(p["request"].clone())?}else{
            tracing::info!(
                legacy_path = "task_commands::normalize",
                workspace = %workspace,
                method = name,
                "cloud legacy path telemetry"
            );
            normalize(name,&p).inspect_err(|error|tracing::warn!(workspace=%workspace,chat=?chat,method=name,error=%format!("{error:#}"),"cloud task command refused before sending"))?
        };
        // A server older than this app takes fewer files per message (eight)
        // and would refuse more with a generic error: say so first.
        let files=action_files(&request.action);
        ensure!(files<=attachment_limit,"{}",zuse_protocol::cloud_assets::too_many_message(attachment_limit));
        scoped(&auth,&account,organization.as_deref())?;
        let query=if name==methods::CLOUD_TASK_COMMAND {submit_query(&p)} else {Vec::new()};
        command_id=Some(request.command_id.clone());
        let attempt_failed=|command:&str,attempt:&'static str,error:&anyhow::Error|{
            tracing::warn!(workspace=%workspace,chat=?chat,method=name,command_id=%command,attempt,reason=%super::failure_log::reason(error),error=%format!("{error:#}"),"cloud task command not admitted");
        };
        let result=api.request_scoped(&token,&["v1","cloud","workspaces",&workspace,"task-commands"],Some(serde_json::to_value(&request)?),organization.as_deref(),&query).await;
        if let Err(error)=&result {attempt_failed(&request.command_id,"first",error);}
        // The exact typed body/ID is retained by this owned operation. A lost HTTP
        // response never becomes a different command or an opaque guest RPC.
        let result=match result {Ok(value)=>value,Err(original) if original.downcast_ref::<super::TaskRejection>().is_some()||original.downcast_ref::<super::unknown_outcome::UnknownOutcome>().is_some()=>return Err(original),Err(original)=>{
            scoped(&auth,&account,organization.as_deref())?;
            match api.request_scoped(&token,&["v1","cloud","workspaces",&workspace,"task-commands"],Some(serde_json::to_value(&request)?),organization.as_deref(),&query).await{
                Ok(value)=>value,Err(retry)=>{attempt_failed(&request.command_id,"retry",&retry);return Err(original)},
            }
        }};
        scoped(&auth,&account,organization.as_deref())?;
        ensure!(result["durablyAdmitted"]==true&&result["commandId"]==request.command_id,"The cloud action did not return its durable admission identity. Check its original action before retrying.");
        let attachment=passive_attachment(&auth,&account,organization.as_deref(),&workspace,&request,&result)?;
        let mut response=if name==methods::CREATE_THREAD_SESSION {registered_chat(&p,&result)?} else {result};
        if let Some(attachment)=attachment {response["passiveAttachment"]=attachment;}
        Ok(Some(RpcReply::Stream(futures::stream::once(async move{json!({"id":id,"ok":response})}).boxed())))
    }.await;
    // Files staged for this computer are forgotten once another account or
    // workspace is selected, and only then: any other failed call (a thumbnail
    // that can't be read, a refused command) says nothing about an upload
    // still on its way.
    let (api, auth, account, organization, workspace) = cleanup;
    if run.is_err() && scoped(&auth, &account, organization.as_deref()).is_err() {
        api.task_commands
            .uploads
            .revoke(&account, organization.as_deref(), &workspace);
    }
    run.map_err(|error| {
        // The real cause is logged here, where it is still known; the app
        // gets a sentence that names the same reason.
        let reason = super::failure_log::reason(&error);
        tracing::warn!(
            workspace = %logged_workspace,
            chat = ?chat,
            method = name,
            command_id = ?command_id,
            reason = %reason,
            error = %format!("{error:#}"),
            "cloud task command failed"
        );
        if let Some(rejection) = error.downcast_ref::<super::TaskRejection>() {
            rejection.rpc()
        } else if let Some(unknown) = error.downcast_ref::<super::unknown_outcome::UnknownOutcome>()
        {
            unknown.rpc()
        } else if super::task_command_not_admitted(&error) {
            // The server was not reached, or failed before answering (a
            // deploy, a restart): nothing new was admitted under this command
            // id, and admission is idempotent by it. The app sends the same
            // request again instead of showing a final failure.
            RpcError::Capability(zuse_protocol::cloud_task_commands::TASK_UNREACHABLE.into())
        } else {
            let description = error.to_string();
            let code = error
                .downcast_ref::<super::CloudHttpFailure>()
                .and_then(|super::CloudHttpFailure(_, code)| code.as_deref())
                .unwrap_or(&description);
            RpcError::Failed(action_failure_message(code, &reason))
        }
    })
}

/// The sentence for a failed cloud action. `error` is the server's code (or
/// the error text when it gave none); `reason` is the stable reason the
/// sentence always ends with, so a shown or copied failure says what failed.
pub(super) fn action_failure_message(error: &str, reason: &str) -> String {
    let with_reason = |message: &str| {
        if reason.is_empty() || message.contains(reason) {
            message.to_owned()
        } else {
            format!("{message} ({reason})")
        }
    };
    if error.contains(zuse_protocol::workspace_account::WORKSPACE_PLAN_REQUIRED) {
        return with_reason(
            "This workspace needs a paid plan. Open Settings → Billing to upgrade.",
        );
    }
    if human_sentence(reason) {
        // The cause already reads as a sentence: show it as it is, never
        // wrapped in a second, generic one.
        reason.to_owned()
    } else {
        with_reason("The cloud didn't take that change. Check the queue, then try again.")
    }
}

/// Whether a failure's reason is a sentence for people (it ends like one)
/// rather than a code such as `http 503 workspace_gateway_reconnecting`.
fn human_sentence(reason: &str) -> bool {
    let reason = reason.trim();
    reason.contains(' ') && reason.ends_with(['.', '!', '?'])
}

/// Read-only projection of a durable initial admission, visibly distinct from
/// the guest's transcript format/cursor and never an execution authority.
/// An API-registered empty conversation is a local presentation, never a guest checkpoint.
pub(super) fn registered_head(
    workspace: &Workspace,
    session_id: &str,
    session: &Value,
) -> Result<zuse_model::cloud::Head> {
    ensure!(
        session["sessionId"].as_str() == Some(session_id)
            && session["threadId"].as_str() == Some(workspace.chat_id.as_str()),
        "Cloud conversation scope changed."
    );
    let mut value = session
        .get("chat")
        .cloned()
        .unwrap_or_else(|| session.clone());
    value["id"] = json!(session_id);
    value["threadId"] = json!(workspace.chat_id);
    value["deviceId"] = json!(format!("cloud:{}", workspace.workspace_id));
    value["cwd"] = json!(".");
    value["archived"] = json!(false);
    ensure!(
        value["config"].is_object(),
        "Cloud conversation configuration is unavailable."
    );
    let chat: zuse_protocol::Chat = serde_json::from_value(value)?;
    let rows = Vec::new();
    Ok(zuse_model::cloud::Head {
        slack_results: Default::default(),
        agent_usage: None,
        schema_version: 1,
        payload_format: "zuse-cloud-admission-v1".into(),
        workspace_id: workspace.workspace_id.clone(),
        session_id: session_id.into(),
        runtime_generation: 0,
        cursor: zuse_model::cloud::Cursor {
            epoch: format!("admission-session:{session_id}"),
            version: 0,
        },
        chat: chat.clone(),
        conversations: vec![chat],
        transcript: zuse_model::TranscriptUpdate {
            frame: zuse_model::TranscriptFrame::Reset {
                reset: rows.clone().into(),
            },
            context_usage: None,
            thread_goal: None,
            replay_baseline: Some(zuse_model::TranscriptBaseline::capture(&rows)),
            rejected_sends: Vec::new(),
        },
        queue: json!([]),
        queue_paused: session["queuePaused"].as_bool().unwrap_or(false),
        older_message_sequence: None,
    })
}

pub(super) fn admission_head(
    workspace: &Workspace,
    intent: &Value,
    at: i64,
    queue_paused: bool,
) -> Result<zuse_model::cloud::Head> {
    let time = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(at)
        .ok_or_else(|| anyhow::anyhow!("Invalid cloud admission timestamp."))?;
    let harness = if intent["agent"] == "claude" {
        json!("claude-code")
    } else {
        intent["agent"].clone()
    };
    let sandbox = match intent["runtimeMode"].as_str() {
        Some("full-access") => "danger-full-access",
        Some("auto") => "auto",
        _ => "workspace-write",
    };
    let chat: zuse_protocol::Chat = serde_json::from_value(
        json!({"id":workspace.initial_session_id,"deviceId":format!("cloud:{}",workspace.workspace_id),"title":intent["title"],"archived":workspace.archived(),"cwd":".","branch":workspace.branch,"checkoutId":null,"config":{"harness":harness,"model":intent["model"],"reasoning":intent["reasoning"],"modelOptions":intent.get("modelOptions").cloned().unwrap_or(json!({})),"sandbox":sandbox},"lastMessagePreview":intent["firstMessage"],"lastMessageAt":time,"createdAt":time,"threadId":workspace.chat_id}),
    )?;
    let assets: Vec<Asset> =
        serde_json::from_value(intent.get("attachments").cloned().unwrap_or(json!([])))?;
    let refs = assets.iter().map(asset_ref).collect::<Result<Vec<_>>>()?;
    let text = zuse_protocol::message_attachments::with_attachments(
        intent["firstMessage"].as_str().unwrap_or_default(),
        &refs,
    );
    let rows = vec![zuse_model::SessionMessageEntry {
        id: intent["turnId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .unwrap_or(&workspace.initial_session_id)
            .to_owned(),
        role: zuse_model::MessageRole::User,
        parts: vec![zuse_model::MessagePart::Text {
            id: "admission-text".into(),
            text,
        }],
        created_at: at,
        device_id: chat.device_id.clone(),
        status: None,
        continuation_of: None,
        duration_ms: None,
    }];
    Ok(zuse_model::cloud::Head {
        slack_results: Default::default(),
        agent_usage: None,
        schema_version: 1,
        payload_format: "zuse-cloud-admission-v1".into(),
        workspace_id: workspace.workspace_id.clone(),
        session_id: workspace.initial_session_id.clone(),
        runtime_generation: 0,
        cursor: zuse_model::cloud::Cursor {
            epoch: format!(
                "admission:{}",
                intent["commandId"]
                    .as_str()
                    .unwrap_or(&workspace.workspace_id)
            ),
            version: 0,
        },
        chat: chat.clone(),
        conversations: vec![chat],
        transcript: zuse_model::TranscriptUpdate {
            frame: zuse_model::TranscriptFrame::Reset {
                reset: rows.clone().into(),
            },
            context_usage: None,
            thread_goal: None,
            replay_baseline: Some(zuse_model::TranscriptBaseline::capture(&rows)),
            rejected_sends: Vec::new(),
        },
        queue: json!([]),
        queue_paused,
        older_message_sequence: None,
    })
}

#[cfg(test)]
mod tests;
